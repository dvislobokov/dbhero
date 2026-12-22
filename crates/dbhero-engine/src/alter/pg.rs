use super::{Column, Dialect, Index, Script, Snapshot, Source, TableId, create::Unconfirmed, msg};
use crate::pg;
use anyhow::{Context, Result, ensure};
use postgres::{IsolationLevel, Transaction};

const RELATION: &str = "
    SELECT c.oid, current_database(), pg_has_role(c.relowner,'USAGE') AND NOT pg_is_in_recovery(),
           has_schema_privilege(n.oid,'CREATE')
    FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE n.nspname=$1 AND c.relname=$2 AND c.relkind='r' AND c.reloftype=0
      AND has_schema_privilege(n.oid,'USAGE')
      AND (has_table_privilege(c.oid,'SELECT') OR pg_has_role(c.relowner,'USAGE'))
      AND NOT EXISTS (SELECT 1 FROM pg_inherits WHERE inhparent=c.oid OR inhrelid=c.oid)";

const COLUMNS: &str = "
    SELECT a.attname, format_type(a.atttypid,a.atttypmod), a.attnotnull OR t.typnotnull,
           COALESCE(pg_get_expr(ad.adbin,ad.adrelid),''),
           EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conrelid=a.attrelid
                   AND k.contype='p' AND a.attnum=ANY(k.conkey)),
           a.attidentity='' AND a.attgenerated='' AND NOT EXISTS (
               SELECT 1 FROM pg_depend d JOIN pg_class s ON s.oid=d.objid AND s.relkind='S'
               WHERE d.refclassid='pg_class'::regclass AND d.refobjid=a.attrelid
                 AND d.refobjsubid=a.attnum AND d.classid='pg_class'::regclass),
           a.attcollation=t.typcollation AND t.typtype='b',
           a.attgenerated<>'', a.attnum, a.attcollation
    FROM pg_attribute a JOIN pg_type t ON t.oid=a.atttypid
    LEFT JOIN pg_attrdef ad ON ad.adrelid=a.attrelid AND ad.adnum=a.attnum
    WHERE a.attrelid=$1 AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum";

const INDEXES: &str = "
    SELECT c.relname, i.indisunique,
           NOT (i.indisprimary OR i.indisreplident OR i.indisclustered OR
                EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid=i.indexrelid)),
           ARRAY(SELECT COALESCE(a.attname::text,'…')
                 FROM unnest(i.indkey) WITH ORDINALITY p(num,pos)
                 LEFT JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=p.num
                 ORDER BY p.pos),
           pg_get_indexdef(i.indexrelid), i.indexrelid,
           ARRAY(SELECT a.attname::text FROM pg_depend d
                 JOIN pg_attribute a ON a.attrelid=d.refobjid AND a.attnum=d.refobjsubid
                 WHERE (i.indpred IS NOT NULL OR i.indexprs IS NOT NULL)
                   AND d.classid='pg_class'::regclass AND d.objid=i.indexrelid
                   AND d.refclassid='pg_class'::regclass AND d.refobjid=i.indrelid
                   AND d.refobjsubid>0 ORDER BY a.attnum)
    FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid
    WHERE i.indrelid=$1 ORDER BY i.indexrelid";

// Include inbound references. DROP COLUMN silently removes local checks
// and indexes, even with RESTRICT, so protect the participating columns.
const CONSTRAINTS: &str = "
    SELECT k.conname, pg_get_constraintdef(k.oid),
           ARRAY(SELECT a.attname::text FROM pg_attribute a WHERE a.attrelid=$1 AND
               ((k.conrelid=$1 AND a.attnum=ANY(k.conkey)) OR
                (k.confrelid=$1 AND a.attnum=ANY(k.confkey))))
    FROM pg_constraint k WHERE (k.conrelid=$1 OR k.confrelid=$1)
    AND k.contype IN ('f','p','u','x','c') ORDER BY k.oid";

const PRIMARY: &str = "
    SELECT k.conname,
           ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY p(num,pos)
                 JOIN pg_attribute a ON a.attrelid=k.conrelid AND a.attnum=p.num
                 ORDER BY p.pos)
    FROM pg_constraint k WHERE k.conrelid=$1 AND k.contype='p'";

pub(super) fn load(source: &Source, id: &TableId) -> Result<Snapshot> {
    let mut conn = pg::connect(source)?;
    let mut tx = conn
        .build_transaction()
        .read_only(true)
        .isolation_level(IsolationLevel::RepeatableRead)
        .start()?;
    tx.batch_execute(
        "SET LOCAL search_path TO pg_catalog, pg_temp; SET LOCAL standard_conforming_strings=on",
    )?;
    let snapshot = read(source, &mut tx, id)?;
    tx.rollback()?;
    Ok(snapshot)
}

fn read(source: &Source, tx: &mut Transaction<'_>, id: &TableId) -> Result<Snapshot> {
    let row = tx
        .query_opt(RELATION, &[&id.schema, &id.name])?
        .context(msg::unsupported())?;
    let oid: u32 = row.try_get(0)?;
    ensure!(row.try_get::<_, String>(1)? == source.label(), msg::stale());
    let mut snapshot = Snapshot::new(Dialect::Pg, id, row.try_get(2)?);
    snapshot.can_rename &= row.try_get::<_, bool>(3)?;
    snapshot.can_primary = snapshot.can_alter;
    snapshot.revision.push(oid.to_string());
    if let Some(r) = tx.query_opt(PRIMARY, &[&oid])? {
        snapshot.primary_key = Some((r.try_get(0)?, r.try_get(1)?));
    }

    for r in tx.query(COLUMNS, &[&oid])? {
        let ordinary: bool = r.try_get(5)?;
        let expression: String = r.try_get(3)?;
        let generated: bool = r.try_get(7)?;
        snapshot.revision.push(format!(
            "{}:{}:{expression}",
            r.try_get::<_, i16>(8)?,
            r.try_get::<_, u32>(9)?
        ));
        snapshot.columns.push(Column {
            name: r.try_get(0)?,
            data_type: r.try_get(1)?,
            not_null: r.try_get(2)?,
            default: if generated { String::new() } else { expression },
            primary: r.try_get(4)?,
            can_rename: !generated,
            can_modify: ordinary && r.try_get(6)?,
            can_default: ordinary,
            can_drop: ordinary,
            ..Default::default()
        });
    }
    for r in tx.query(INDEXES, &[&oid])? {
        let related: Vec<String> = r.try_get(6)?;
        if !related.is_empty() {
            snapshot.index_dependencies.insert(r.try_get(0)?, related);
        }
        snapshot.indexes.push(Index {
            name: r.try_get(0)?,
            unique: r.try_get(1)?,
            can_drop: r.try_get(2)?,
            columns: r.try_get(3)?,
            ..Default::default()
        });
        snapshot.revision.push(r.try_get(4)?);
        snapshot.revision.push(r.try_get::<_, u32>(5)?.to_string());
    }
    for r in tx.query(CONSTRAINTS, &[&oid])? {
        let name: String = r.try_get(0)?;
        snapshot.revision.push(r.try_get(1)?);
        for column in r.try_get::<_, Vec<String>>(2)? {
            snapshot.protect(&column, &name);
        }
    }
    Ok(snapshot)
}

pub(super) fn apply(source: &Source, old: &Snapshot, script: &Script) -> Result<()> {
    let mut conn = pg::connect(source)?;
    let mut tx = conn
        .build_transaction()
        .read_only(false)
        .isolation_level(IsolationLevel::ReadCommitted)
        .start()?;
    tx.batch_execute(
        "SET LOCAL lock_timeout='5s'; SET LOCAL search_path TO pg_catalog, pg_temp;
                      SET LOCAL standard_conforming_strings=on",
    )?;
    // Use READ COMMITTED here. Read the current catalog *after* obtaining
    // the lock even if a concurrent ALTER committed during the wait.
    let lock = format!("LOCK TABLE ONLY {} IN ACCESS EXCLUSIVE MODE", old.table()?);
    tx.execute(lock.as_str(), &[])?;
    old.verify(read(source, &mut tx, &old.id)?)?;
    for sql in script.commands() {
        tx.execute(sql.as_str(), &[])?;
    }
    match tx.commit() {
        Ok(()) => Ok(()),
        Err(e) if e.as_db_error().is_some() => Err(e.into()),
        Err(e) => Err(anyhow::Error::new(e).context(Unconfirmed)),
    }
}
