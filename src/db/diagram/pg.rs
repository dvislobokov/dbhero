//! Fetch a consistent snapshot from pg_catalog. Only permission-checked
//! relation OIDs from the first batch can appear in the index or FK batches.
use super::{
    BTreeMap, BTreeSet, Column, Definition, Metadata, ROW_LIMIT, Reference, Selection, Source,
    TableId, groups,
};
use anyhow::Result;
use postgres::{IsolationLevel, Transaction};

const NEIGHBORS: &str = "
    SELECT DISTINCT peer_ns.nspname, peer.relname
    FROM pg_namespace AS ns
    JOIN pg_class AS root ON root.relnamespace=ns.oid
    JOIN pg_constraint AS fk ON fk.conrelid=root.oid OR fk.confrelid=root.oid
    JOIN pg_class AS peer ON peer.oid=CASE WHEN fk.conrelid=root.oid
                                         THEN fk.confrelid ELSE fk.conrelid END
    JOIN pg_namespace AS peer_ns ON peer_ns.oid=peer.relnamespace
    WHERE ns.nspname=$1 AND root.relname=$2 AND fk.contype='f' AND fk.conparentid=0
      AND root.relkind IN ('r','p','f') AND peer.relkind IN ('r','p','f')
      AND has_schema_privilege(ns.oid,'USAGE') AND has_table_privilege(root.oid,'SELECT')
      AND has_schema_privilege(peer_ns.oid,'USAGE') AND has_table_privilege(peer.oid,'SELECT')
    ORDER BY peer_ns.nspname, peer.relname LIMIT $3";

const COLUMNS: &str = "
    SELECT wanted.pos, c.oid, a.attname, format_type(a.atttypid,a.atttypmod),
           coalesce(a.attnum=ANY(pk.conkey),false),
           NOT (a.attnotnull OR ty.typnotnull)
    FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS wanted(ns, rel, pos)
    JOIN pg_namespace AS n ON n.nspname=wanted.ns
    JOIN pg_class AS c ON c.relnamespace=n.oid AND c.relname=wanted.rel
    LEFT JOIN pg_attribute AS a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
    LEFT JOIN pg_type AS ty ON ty.oid=a.atttypid
    LEFT JOIN pg_constraint AS pk ON pk.conrelid=c.oid AND pk.contype='p'
    WHERE c.relkind IN ('r','p','f') AND has_schema_privilege(n.oid,'USAGE')
      AND has_table_privilege(c.oid,'SELECT')
    ORDER BY wanted.pos, a.attnum LIMIT $3";

// INCLUDE columns do not participate in uniqueness. Expressions and partial
// indexes do not prove a global uniqueness property of the FK columns.
const UNIQUE: &str = "
    SELECT i.indrelid, i.indexrelid, a.attname
    FROM pg_index AS i
    CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(num, pos)
    JOIN pg_attribute AS a ON a.attrelid=i.indrelid AND a.attnum=k.num
    WHERE i.indrelid=ANY($1::oid[]) AND i.indisunique AND NOT i.indisprimary
      AND i.indisvalid AND i.indisready AND i.indpred IS NULL AND i.indexprs IS NULL
      AND k.pos<=i.indnkeyatts
    ORDER BY i.indrelid, i.indexrelid, k.pos LIMIT $2";

// Read each declared FK once, without the copies on individual partitions.
// Parallel unnest preserves the correspondence of composite columns.
const LINKS: &str = "
    SELECT f.conrelid, f.confrelid, f.oid, f.conname, f.confmatchtype='f',
           src.attname, dst.attname
    FROM pg_constraint AS f
    CROSS JOIN LATERAL unnest(f.conkey,f.confkey) WITH ORDINALITY AS p(src, dst, pos)
    JOIN pg_attribute AS src ON src.attrelid=f.conrelid AND src.attnum=p.src
    JOIN pg_attribute AS dst ON dst.attrelid=f.confrelid AND dst.attnum=p.dst
    WHERE f.contype='f' AND f.conparentid=0
      AND f.conrelid=ANY($1::oid[]) AND f.confrelid=ANY($1::oid[])
    ORDER BY f.conrelid, f.confrelid, f.conname, f.oid, p.pos LIMIT $2";

pub(super) fn read(
    source: &Source,
    selected: &mut Selection,
    available: &[TableId],
) -> Result<Metadata> {
    let mut client = crate::db::pg::connect(source)?;
    let mut tx = client
        .build_transaction()
        .read_only(true)
        .isolation_level(IsolationLevel::RepeatableRead)
        .start()?;
    tx.batch_execute("SET LOCAL search_path TO pg_catalog, pg_temp")?;
    if let Some(root) = selected.root() {
        let peers = tx
            .query(NEIGHBORS, &[&root.schema, &root.name, &ROW_LIMIT])?
            .into_iter()
            .map(|row| {
                Ok(TableId {
                    schema: row.try_get(0)?,
                    name: row.try_get(1)?,
                })
            })
            .collect::<Result<BTreeSet<_>>>()?;
        selected.truncated |= peers.len() >= ROW_LIMIT as usize;
        selected.expand(available, peers, false);
    }
    let metadata = metadata(&mut tx, selected)?;
    tx.rollback()?;
    Ok(metadata)
}

fn metadata(tx: &mut Transaction<'_>, selected: &mut Selection) -> Result<Metadata> {
    let mut out = Metadata::default();
    let (schemas, names): (Vec<_>, Vec<_>) = selected
        .ids
        .iter()
        .map(|id| (id.schema.as_str(), id.name.as_str()))
        .unzip();
    let rows = tx
        .query(COLUMNS, &[&schemas, &names, &ROW_LIMIT])?
        .into_iter()
        .map(|r| -> Result<_> {
            let pos: i64 = r.try_get(0)?;
            let oid: u32 = r.try_get(1)?;
            // Empty PostgreSQL tables are legal. Keep them as isolated nodes.
            let column = match r.try_get::<_, Option<String>>(2)? {
                Some(name) => Some(Column {
                    name,
                    ty: r.try_get(3)?,
                    primary: r.try_get(4)?,
                    nullable: r.try_get(5)?,
                }),
                None => None,
            };
            Ok(((pos as usize - 1, oid), column))
        });
    let mut objects = BTreeMap::new();
    for ((pos, oid), columns) in groups(rows, &mut out.truncated)? {
        let id = &selected.ids[pos];
        objects.insert(oid, id);
        out.tables.insert(
            id.clone(),
            Definition {
                columns: columns.into_iter().flatten().collect(),
                unique: Vec::new(),
            },
        );
    }
    if objects.is_empty() {
        return Ok(out);
    }
    let oids = objects.keys().copied().collect::<Vec<_>>();
    let rows = tx
        .query(UNIQUE, &[&oids, &ROW_LIMIT])?
        .into_iter()
        .map(|r| -> Result<_> {
            Ok((
                (r.try_get::<_, u32>(0)?, r.try_get::<_, u32>(1)?),
                r.try_get(2)?,
            ))
        });
    for ((oid, _), key) in groups(rows, &mut out.truncated)? {
        if let Some(table) = out.tables.get_mut(objects[&oid]) {
            table.unique.push(key);
        }
    }

    let rows = tx
        .query(LINKS, &[&oids, &ROW_LIMIT])?
        .into_iter()
        .map(|r| -> Result<_> {
            Ok((
                (
                    r.try_get::<_, u32>(0)?,
                    r.try_get::<_, u32>(1)?,
                    r.try_get::<_, u32>(2)?,
                    r.try_get::<_, String>(3)?,
                    r.try_get::<_, bool>(4)?,
                ),
                (r.try_get(5)?, r.try_get(6)?),
            ))
        });
    for ((a, b, _, name, full), columns) in groups(rows, &mut out.truncated)? {
        let from = objects[&a].clone();
        if full {
            selected
                .match_full
                .entry(from.clone())
                .or_default()
                .insert(name.clone());
        }
        out.links.push(Reference {
            name,
            from,
            to: objects[&b].clone(),
            columns,
        });
    }
    Ok(out)
}

#[test]
fn metadata_queries_are_single_postgres_queries() {
    for sql in [NEIGHBORS, COLUMNS, UNIQUE, LINKS] {
        let statements =
            sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::PostgreSqlDialect {}, sql)
                .unwrap();
        assert!(matches!(
            statements.as_slice(),
            [sqlparser::ast::Statement::Query(_)]
        ));
    }
}
