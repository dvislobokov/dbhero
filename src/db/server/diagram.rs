//! ER catalog reader. Each request uses one connection and at most three
//! parameterized metadata queries, irrespective of how many tables it covers.
use super::{Engine, Profile};
use crate::{
    db::diagram::{
        Column, Definition, MAX_COLUMNS, MAX_LINKS, MAX_TABLES, Metadata, Reference, TableId,
    },
    i18n as tr,
};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod queries;
#[cfg(test)]
mod tests;

const MAX_PARTS: usize = MAX_COLUMNS;
type Row = Vec<String>;
type Fields = BTreeMap<TableId, HashMap<String, usize>>;

impl Profile {
    pub(in crate::db) fn diagram_metadata(&self, ids: &[TableId]) -> Result<Metadata> {
        if ids.is_empty() {
            return Ok(Metadata::default());
        }
        let mut session = self.connect()?;
        load(self.engine, ids, |sql, args| session.meta(sql, args))
    }
}

fn load(
    engine: Engine,
    ids: &[TableId],
    mut query: impl FnMut(&str, &[&str]) -> Result<Vec<Row>>,
) -> Result<Metadata> {
    let mut result = Metadata::default();
    let mut wanted = BTreeSet::new();
    for id in ids {
        if wanted.contains(id) {
            continue;
        }
        if wanted.len() == MAX_TABLES {
            result.truncated = true;
            break;
        }
        wanted.insert(id.clone());
    }
    if wanted.is_empty() {
        return Ok(result);
    }
    let ms = engine == Engine::Ms;
    let sql = if ms {
        queries::mssql(wanted.len())
    } else {
        queries::mysql(wanted.len())
    };
    let mut params: Vec<_> = wanted
        .iter()
        .flat_map(|id| [id.schema.as_str(), id.name.as_str()])
        .collect();
    let fields = columns(&mut result, &wanted, query(&sql.columns, &params)?)?;
    if fields.is_empty() {
        return Ok(result);
    }
    keys(&mut result, &fields, query(&sql.keys, &params)?)?;
    if !ms {
        // MySQL binds incoming and outgoing endpoints positionally.
        params.extend_from_within(..);
    }
    links(&mut result, &wanted, &fields, query(&sql.links, &params)?)?;
    Ok(result)
}

// Queries order parts of each logical record consecutively and fetch one
// extra row. A cap falling inside a record drops the entire incomplete group.
fn bounded(
    mut rows: Vec<Row>,
    width: usize,
    group: usize,
    limit: usize,
    result: &mut Metadata,
) -> Result<Vec<Row>> {
    ensure!(
        rows.iter().all(|r| r.len() == width),
        tr::driver_unavailable()
    );
    if rows.len() > limit {
        result.truncated = true;
        let mut end = limit;
        while end > 0 && rows[end - 1][..group] == rows[limit][..group] {
            end -= 1;
        }
        rows.truncate(end);
    }
    rows.dedup();
    Ok(rows)
}

fn columns(result: &mut Metadata, wanted: &BTreeSet<TableId>, rows: Vec<Row>) -> Result<Fields> {
    let mut fields = Fields::new();
    let rows = bounded(rows, 6, 2, MAX_COLUMNS, result)?;
    for table in rows.chunk_by(|a, b| a[..2] == b[..2]) {
        let id = TableId::new(&table[0][0], &table[0][1]);
        // Do not admit another table through a case-insensitive catalog join.
        if !wanted.contains(&id) {
            continue;
        }
        let mut def = Definition::default();
        let mut positions = HashMap::with_capacity(table.len());
        for row in table {
            let name = &row[2];
            if name.is_empty() || positions.contains_key(name) {
                continue;
            }
            positions.insert(name.clone(), def.columns.len());
            def.columns.push(Column {
                name: name.clone(),
                ty: row[3].clone(),
                nullable: row[4] == "1",
                primary: false,
            });
            result.truncated |= row[5] == "1";
        }
        if !def.columns.is_empty() {
            fields.insert(id.clone(), positions);
            result.tables.insert(id, def);
        }
    }
    Ok(fields)
}

fn keys(result: &mut Metadata, fields: &Fields, rows: Vec<Row>) -> Result<()> {
    let rows = bounded(rows, 6, 3, MAX_PARTS, result)?;
    let mut seen = BTreeSet::new();
    for parts in rows.chunk_by(|a, b| a[..3] == b[..3]) {
        let head = &parts[0];
        let id = TableId::new(&head[0], &head[1]);
        let Some(table) = result.tables.get_mut(&id) else {
            continue;
        };
        let positions = &fields[&id];
        // An expression, prefix, invisible column or gap in the sequence
        // invalidates the entire key, including any visible prefix.
        if !parts.iter().enumerate().all(|(i, part)| {
            part[4].parse::<usize>() == Ok(i + 1) && positions.contains_key(&part[5])
        }) {
            continue;
        }
        if head[3] == "1" {
            for part in parts {
                table.columns[positions[&part[5]]].primary = true;
            }
        } else {
            let columns: Vec<_> = parts.iter().map(|p| p[5].clone()).collect();
            if seen.insert((id, columns.clone())) {
                table.unique.push(columns);
            }
        }
    }
    Ok(())
}

fn links(
    result: &mut Metadata,
    wanted: &BTreeSet<TableId>,
    fields: &Fields,
    rows: Vec<Row>,
) -> Result<()> {
    let rows = bounded(rows, 8, 5, MAX_PARTS, result)?;
    for parts in rows.chunk_by(|a, b| a[..5] == b[..5]) {
        let head = &parts[0];
        let from = TableId::new(&head[0], &head[1]);
        let to = TableId::new(&head[3], &head[4]);
        // Discovery of neighbours needs one endpoint outside the selection.
        // Never reintroduce a requested but inaccessible or truncated table.
        if (!fields.contains_key(&from) && !fields.contains_key(&to))
            || (wanted.contains(&from) && !fields.contains_key(&from))
            || (wanted.contains(&to) && !fields.contains_key(&to))
        {
            continue;
        }
        let visible = |id: &TableId, col: &str| {
            !col.is_empty() && fields.get(id).is_none_or(|names| names.contains_key(col))
        };
        if !parts.iter().enumerate().all(|(i, part)| {
            part[5].parse::<usize>() == Ok(i + 1)
                && visible(&from, &part[6])
                && visible(&to, &part[7])
        }) {
            continue;
        }
        if result.links.len() == MAX_LINKS {
            result.truncated = true;
            break;
        }
        result.links.push(Reference {
            from,
            to,
            name: head[2].clone(),
            columns: parts.iter().map(|r| (r[6].clone(), r[7].clone())).collect(),
        });
    }
    Ok(())
}
