//! SQLite exposes foreign keys by (table, id, seq), not by constraint name.
//! Keep the same stable FK labels as the object browser.
use super::{
    BTreeSet, Column, Definition, HashMap, Metadata, ROW_LIMIT, Reference, Selection, Source,
    TableId, groups,
};
use anyhow::Result;
use rusqlite::{Connection, params};

const NEIGHBORS: &str = r#"
    SELECT DISTINCT lower(CASE WHEN s.name=?1 THEN f."table" ELSE s.name END) AS peer
    FROM main.sqlite_schema AS s
    CROSS JOIN pragma_foreign_key_list(s.name, 'main') AS f
    WHERE s.type='table' AND s.name NOT GLOB 'sqlite_*'
      AND instr(lower(s.sql),'references') > 0
      AND (s.name=?1 OR f."table"=?1 COLLATE NOCASE)
    ORDER BY peer LIMIT ?2"#;

// pos is the caller's position, not a rowid. Join sqlite_schema again so
// dropping a table or replacing it with a view invalidates stale tree entries.
const SELECTED: &str = "
    WITH wanted AS MATERIALIZED (
        SELECT t.key AS pos, s.name
        FROM json_each(?1) AS t JOIN main.sqlite_schema AS s ON s.name=t.value
        WHERE s.type='table' AND s.name NOT GLOB 'sqlite_*'
    )";

// Ordinary SQLite PRIMARY KEYs can be NULL. Only a genuine INTEGER rowid
// alias has implicit NOT NULL without a PK index (unlike PRIMARY KEY DESC).
const COLUMNS: &str = r#"
    SELECT t.pos, c.name, c.type, c.pk,
           c."notnull"=0 AND NOT (
               c.pk=1 AND c.type='INTEGER' COLLATE NOCASE AND NOT EXISTS (
                   SELECT 1 FROM pragma_index_list(t.name, 'main') AS i WHERE i.origin='pk'
               )
           )
    FROM wanted AS t CROSS JOIN pragma_table_xinfo(t.name, 'main') AS c
    WHERE c.hidden<>1
    ORDER BY t.pos, c.cid LIMIT ?2"#;

const UNIQUE: &str = r#"
    SELECT t.pos, i.seq, k.name
    FROM wanted AS t CROSS JOIN pragma_index_list(t.name, 'main') AS i
    CROSS JOIN pragma_index_info(i.name, 'main') AS k
    WHERE i."unique"=1 AND i.partial=0 AND i.origin<>'pk'
    ORDER BY t.pos, i.seq, k.seqno LIMIT ?2"#;

const LINKS: &str = r#"
    SELECT s.pos, d.pos, f.id, f."from", f."to"
    FROM wanted AS s CROSS JOIN pragma_foreign_key_list(s.name, 'main') AS f
    JOIN wanted AS d ON d.name=f."table" COLLATE NOCASE
    ORDER BY s.pos, f.id, f.seq LIMIT ?2"#;

pub(super) fn read(
    source: &Source,
    selected: &mut Selection,
    available: &[TableId],
) -> Result<Metadata> {
    let mut db = source.sqlite()?;
    let tx = db.transaction()?;
    if let Some(root) = selected.root() {
        let peers = tx
            .prepare(NEIGHBORS)?
            .query_map(params![root.name, ROW_LIMIT], |r| {
                Ok(TableId::new("main", r.get::<_, String>(0)?))
            })?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        selected.truncated |= peers.len() >= ROW_LIMIT as usize;
        selected.expand(available, peers, true);
    }
    let metadata = metadata(&tx, &selected.ids)?;
    tx.rollback()?;
    Ok(metadata)
}

fn metadata(db: &Connection, ids: &[TableId]) -> Result<Metadata> {
    let names = serde_json::to_string(&ids.iter().map(|id| &id.name).collect::<Vec<_>>())?;
    let mut out = Metadata::default();
    let mut primary = vec![Vec::new(); ids.len()];
    let mut lookup = vec![HashMap::new(); ids.len()];
    let mut columns = db.prepare(&format!("{SELECTED}{COLUMNS}"))?;
    let rows = columns.query_map(params![names, ROW_LIMIT], |r| {
        let pk: usize = r.get(3)?;
        Ok((
            r.get::<_, usize>(0)?,
            (
                pk,
                Column {
                    name: r.get(1)?,
                    ty: r.get(2)?,
                    primary: pk != 0,
                    nullable: r.get(4)?,
                },
            ),
        ))
    })?;
    for (pos, rows) in groups(rows, &mut out.truncated)? {
        let mut table = Definition::default();
        for (pk, col) in rows {
            if pk != 0 {
                primary[pos].push((pk, col.name.clone()));
            }
            lookup[pos].insert(col.name.to_ascii_lowercase(), col.name.clone());
            table.columns.push(col);
        }
        primary[pos].sort_by_key(|(pk, _)| *pk);
        out.tables.insert(ids[pos].clone(), table);
    }

    let mut keys = db.prepare(&format!("{SELECTED}{UNIQUE}"))?;
    let rows = keys.query_map(params![names, ROW_LIMIT], |r| {
        Ok((
            (r.get::<_, usize>(0)?, r.get::<_, usize>(1)?),
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    for ((pos, _), parts) in groups(rows, &mut out.truncated)? {
        // NULL means an expression. Dropping only that part would falsely
        // suggest that the remaining columns are themselves unique.
        if let Some(table) = out.tables.get_mut(&ids[pos])
            && let Some(key) = parts.into_iter().collect::<Option<Vec<String>>>()
        {
            table.unique.push(key);
        }
    }

    let mut links = db.prepare(&format!("{SELECTED}{LINKS}"))?;
    let rows = links.query_map(params![names, ROW_LIMIT], |r| {
        Ok((
            (
                r.get::<_, usize>(0)?,
                r.get::<_, usize>(1)?,
                r.get::<_, usize>(2)?,
            ),
            (r.get::<_, String>(3)?, r.get::<_, Option<String>>(4)?),
        ))
    })?;
    for ((from, to, id), parts) in groups(rows, &mut out.truncated)? {
        // REFERENCES parent without a column list refers to its entire PK
        // in key order. Never guess a target by name or by column position.
        let implicit = parts.iter().all(|(_, target)| target.is_none());
        if implicit && parts.len() != primary[to].len() {
            continue;
        }
        let columns = parts
            .into_iter()
            .enumerate()
            .map(|(i, (a, b))| {
                let local = lookup[from].get(&a.to_ascii_lowercase())?;
                let remote = if implicit {
                    &primary[to][i].1
                } else {
                    lookup[to].get(&b?.to_ascii_lowercase())?
                };
                Some((local.clone(), remote.clone()))
            })
            .collect::<Option<Vec<_>>>();
        if let Some(columns) = columns {
            out.links.push(Reference {
                name: format!("{} · FK {}", ids[from].name, id + 1),
                from: ids[from].clone(),
                to: ids[to].clone(),
                columns,
            });
        }
    }
    Ok(out)
}
