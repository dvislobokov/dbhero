use super::{Column, Dialect, Index, Script, Snapshot, Source, TableId, msg};
use anyhow::{Context, Result, ensure};
use dbhero_core::i18n as tr;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

pub(super) fn load(source: &Source, id: &TableId) -> Result<Snapshot> {
    let (mut db, writable) = match source.sqlite_for_write() {
        Ok(db) => (db, true),
        Err(_) => (source.sqlite()?, false),
    };
    let tx = db.transaction()?;
    let snapshot = read(&tx, id, writable)?;
    tx.rollback()?;
    Ok(snapshot)
}

fn read(db: &Connection, id: &TableId, writable: bool) -> Result<Snapshot> {
    ensure!(
        id.schema == "main" && !id.name.to_ascii_lowercase().starts_with("sqlite_"),
        msg::unsupported()
    );
    let mut snapshot = Snapshot::new(Dialect::Sqlite, id, writable);
    // pragma_table_list distinguishes ordinary tables from views, virtual
    // tables and their internal shadow tables.
    snapshot.strict = db
        .query_row(
            "SELECT strict FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?1",
            [&id.name],
            |r| r.get(0),
        )
        .optional()?
        .context(msg::unsupported())?;
    let version: i64 = db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))?;
    snapshot.revision.push(version.to_string());
    let mut fields = db.prepare(
        r#"SELECT name,type,"notnull",coalesce(dflt_value,''),pk,hidden
           FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#,
    )?;
    let mut rows = fields.query([&id.name])?;
    while let Some(row) = rows.next()? {
        let ordinary = row.get::<_, i32>(5)? == 0;
        snapshot.columns.push(Column {
            name: row.get(0)?,
            data_type: row.get(1)?,
            not_null: row.get(2)?,
            default: row.get(3)?,
            primary: row.get::<_, i32>(4)? > 0,
            can_rename: ordinary,
            can_drop: ordinary,
            // Bundled SQLite has no native type, default or nullability edit.
            ..Default::default()
        });
    }

    let mut indexes = db.prepare(
        r#"SELECT i.name,i."unique",i.origin,coalesce(c.name,'…')
           FROM pragma_index_list(?1,'main') i
           JOIN pragma_index_info(i.name,'main') c ORDER BY i.name,c.seqno"#,
    )?;
    let mut rows = indexes.query([&id.name])?;
    let mut pk_index = false;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        if snapshot.indexes.last().is_none_or(|i| i.name != name) {
            let origin: String = row.get(2)?;
            pk_index |= origin == "pk";
            snapshot.indexes.push(Index {
                name,
                unique: row.get(1)?,
                can_drop: origin == "c",
                ..Default::default()
            });
        }
        if let Some(index) = snapshot.indexes.last_mut() {
            index.columns.push(row.get(3)?);
        }
    }
    // INTEGER PRIMARY KEY aliases the rowid unless backed by a separate
    // index. SQLite permits nullable values in some other primary keys.
    if !pk_index {
        for c in &mut snapshot.columns {
            if c.primary && c.data_type.eq_ignore_ascii_case("INTEGER") {
                c.not_null = true;
            }
        }
    }

    let mut links = db.prepare(
        r#"SELECT f."from",f."table",0 FROM pragma_foreign_key_list(?1,'main') f
           UNION ALL
           SELECT f."to",s.name,1 FROM main.sqlite_schema s
           JOIN pragma_foreign_key_list(s.name,'main') f
           WHERE s.type='table' AND instr(lower(s.sql),'references')>0
             AND f."table"=?1 COLLATE NOCASE"#,
    )?;
    let mut rows = links.query([&id.name])?;
    while let Some(row) = rows.next()? {
        let peer: String = row.get(1)?;
        let dependency = format!("FK · {peer}");
        let column: Option<String> = row.get(0)?;
        if let Some(column) = column {
            snapshot.protect(&column, &dependency);
            if row.get::<_, bool>(2)? {
                // SQLite allows dropping a UNIQUE index that other tables
                // use as their parent key, leaving invalid foreign keys.
                for idx in &mut snapshot.indexes {
                    if idx.unique && idx.columns.iter().any(|c| c.eq_ignore_ascii_case(&column)) {
                        idx.can_drop = false;
                    }
                }
            }
        }
        snapshot.dependencies.insert(dependency);
    }
    let mut triggers =
        db.prepare("SELECT name FROM main.sqlite_schema WHERE type='trigger' AND tbl_name=?1")?;
    for name in triggers.query_map([&id.name], |r| r.get::<_, String>(0))? {
        snapshot.dependencies.insert(name?);
    }
    Ok(snapshot)
}

pub(super) fn apply(source: &Source, old: &Snapshot, script: &Script) -> Result<()> {
    let mut db = source.sqlite_for_write()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    old.verify(read(&tx, &old.id, true)?)?;
    for (i, sql) in script.commands().iter().enumerate() {
        tx.execute(sql, []).with_context(|| tr::ddl_step(i + 1))?;
    }
    tx.commit()?;
    Ok(())
}
