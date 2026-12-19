//! DuckDB reports key constraints per table through duckdb_constraints().
use super::{
    BTreeSet, Column, Definition, HashSet, MAX_COLUMNS, MAX_LINKS, Metadata, ROW_LIMIT, Reference,
    Selection, TableId,
};
use crate::db::duck::connect;
use anyhow::Result;
use duckdb::{Connection, params, types::Value};
use std::path::Path;

const NEIGHBORS: &str = "
    SELECT DISTINCT schema_name,
           CASE WHEN table_name = $2 THEN referenced_table ELSE table_name END
    FROM duckdb_constraints()
    WHERE database_name = current_database() AND constraint_type = 'FOREIGN KEY'
      AND schema_name = $1 AND (table_name = $2 OR referenced_table = $2)
    ORDER BY 2";

const COLUMNS: &str = "
    SELECT column_name, data_type, is_nullable FROM duckdb_columns()
    WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
    ORDER BY column_index";

const CONSTRAINTS: &str = "
    SELECT schema_name, table_name, constraint_type, constraint_column_names,
           referenced_table, referenced_column_names, constraint_name
    FROM duckdb_constraints()
    WHERE database_name = current_database()
      AND constraint_type IN ('PRIMARY KEY', 'UNIQUE', 'FOREIGN KEY')
    ORDER BY schema_name, table_name, constraint_index";

fn names(value: Value) -> Vec<String> {
    match value {
        Value::List(items) | Value::Array(items) => items
            .into_iter()
            .filter_map(|item| match item {
                Value::Text(s) | Value::Enum(s) => Some(s),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

pub(super) fn read(
    path: &Path,
    selected: &mut Selection,
    available: &[TableId],
) -> Result<Metadata> {
    let db = connect(path)?;
    db.execute_batch("BEGIN TRANSACTION READ ONLY")?;
    if let Some(root) = selected.root().cloned() {
        let mut statement = db.prepare(&format!("{NEIGHBORS} LIMIT {ROW_LIMIT}"))?;
        let peers = statement
            .query_map(params![root.schema, root.name], |r| {
                Ok(TableId::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<duckdb::Result<BTreeSet<_>>>()?;
        selected.truncated |= peers.len() >= ROW_LIMIT as usize;
        selected.expand(available, peers, false);
    }
    metadata(&db, &selected.ids)
}

fn metadata(db: &Connection, ids: &[TableId]) -> Result<Metadata> {
    let mut out = Metadata::default();
    let tables = {
        let mut statement = db.prepare(
            "SELECT schema_name, table_name FROM duckdb_tables()
             WHERE database_name = current_database() AND NOT internal AND NOT temporary",
        )?;
        statement
            .query_map([], |r| {
                Ok(TableId::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<duckdb::Result<HashSet<_>>>()?
    };
    // Views have no keys to draw. Skip them like SQLite and PostgreSQL do.
    let ids = ids
        .iter()
        .filter(|id| tables.contains(*id))
        .collect::<Vec<_>>();
    let mut remaining = MAX_COLUMNS;
    let mut statement = db.prepare(COLUMNS)?;
    for id in &ids {
        let mut rows = statement.query(params![id.schema, id.name])?;
        let mut table = Definition::default();
        while let Some(r) = rows.next()? {
            table.columns.push(Column {
                name: r.get(0)?,
                ty: r.get(1)?,
                primary: false,
                nullable: r.get(2)?,
            });
        }
        if table.columns.len() > remaining {
            out.truncated = true;
            break;
        }
        remaining -= table.columns.len();
        out.tables.insert((*id).clone(), table);
    }

    let lookup = out.tables.keys().cloned().collect::<HashSet<TableId>>();
    let mut statement = db.prepare(CONSTRAINTS)?;
    let mut rows = statement.query([])?;
    let mut links = 0;
    while let Some(r) = rows.next()? {
        let from = TableId::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?);
        if !lookup.contains(&from) {
            continue;
        }
        let kind: String = r.get(2)?;
        let local = names(r.get(3)?);
        match kind.as_str() {
            "PRIMARY KEY" => {
                if let Some(table) = out.tables.get_mut(&from) {
                    for column in &mut table.columns {
                        if local.contains(&column.name) {
                            column.primary = true;
                            column.nullable = false;
                        }
                    }
                }
            }
            "UNIQUE" => {
                if let Some(table) = out.tables.get_mut(&from) {
                    table.unique.push(local);
                }
            }
            _ => {
                let Some(target) = r.get::<_, Option<String>>(4)? else {
                    continue;
                };
                let to = TableId::new(from.schema.clone(), target);
                let remote = names(r.get(5)?);
                if !lookup.contains(&to) || local.is_empty() || local.len() != remote.len() {
                    continue;
                }
                if links == MAX_LINKS {
                    out.truncated = true;
                    break;
                }
                links += 1;
                out.links.push(Reference {
                    name: r.get(6)?,
                    from,
                    to,
                    columns: local.into_iter().zip(remote).collect(),
                });
            }
        }
    }
    Ok(out)
}
