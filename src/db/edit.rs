//! Table edits are local until an explicit, single-transaction commit.
//! A plan is bound to the exact source and page it came from. Its statements
//! are constructed here, never from SQL supplied by a console or a form.
use super::*;
use crate::editor::Dialect;
use std::{collections::BTreeMap, sync::Arc};
mod postgres;
mod sqlite;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: String,
    pub nullable: bool,
    pub generated: bool,
    pub defaulted: bool,
}
impl Field {
    pub fn parse(&self, value: &str, dialect: Dialect) -> Result<Cell> {
        ensure!(!value.contains('\0'), tr::bad_value(&self.name));
        let ty = self
            .ty
            .split(['(', ' '])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match ty.as_str() {
            "binary" | "varbinary" | "bytea" | "blob" | "longblob" | "tinyblob" | "mediumblob"
            | "image" => {
                let hex = value
                    .strip_prefix("0x")
                    .or_else(|| value.strip_prefix("\\x"))
                    .context(tr::edit_hex(&self.name))?;
                ensure!(
                    hex.len().is_multiple_of(2) && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                    tr::edit_hex(&self.name)
                );
                let prefix = if dialect == Dialect::Pg { "\\x" } else { "0x" };
                Ok(Cell::new(
                    format!("{prefix}{}", hex.to_ascii_lowercase()),
                    Kind::Binary,
                ))
            }
            "boolean" | "bool" => {
                let text = match value.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" | "t" => "t",
                    "false" | "0" | "f" => "f",
                    _ => bail!(tr::bad_value(&self.name)),
                };
                Ok(Cell::new(text, Kind::Bool))
            }
            "smallint" | "int" | "integer" | "bigint" | "tinyint" | "mediumint" | "int2"
            | "int4" | "int8" => {
                let s = value.trim();
                ensure!(s.parse::<i128>().is_ok(), tr::edit_numeric(&self.name));
                if dialect == Dialect::Sqlite {
                    ensure!(s.parse::<i64>().is_ok(), tr::edit_numeric(&self.name));
                }
                Ok(Cell::new(s, Kind::Number))
            }
            "real" | "numeric" | "decimal" | "double" | "float" | "float4" | "float8" => {
                let s = value.trim();
                ensure!(
                    s.parse::<f64>().is_ok_and(f64::is_finite),
                    tr::edit_numeric(&self.name)
                );
                Ok(Cell::new(s, Kind::Number))
            }
            _ => Ok(Cell::new(value, Kind::Text)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Insert,
    Update,
    Delete,
}
#[derive(Clone)]
pub struct Change {
    pub row: usize,
    pub action: Action,
    // Omitted columns keep their original values, or use defaults on insert.
    pub values: BTreeMap<usize, Cell>,
}

#[derive(Clone)]
pub struct Target {
    pub dialect: Dialect,
    pub schema: String,
    pub name: String,
    pub fields: Vec<Field>,
    pub keys: Vec<usize>,
    pub(super) qualified: String,
}
impl Target {
    pub fn writable(&self, col: usize, insert: bool) -> bool {
        !self.fields[col].generated && (insert || !self.keys.contains(&col))
    }
    pub(super) fn check_shape(&self, cols: &[String], keys: &[String]) -> Result<()> {
        ensure!(
            self.fields.iter().map(|f| &f.name).eq(cols.iter())
                && self
                    .keys
                    .iter()
                    .map(|&i| &self.fields[i].name)
                    .eq(keys.iter()),
            tr::edit_refresh()
        );
        Ok(())
    }
    fn col(&self, i: usize) -> String {
        self.dialect.ident(&self.fields[i].name, true)
    }
}

#[derive(Clone)]
pub struct Buffer {
    pub target: Target,
    pub original: Arc<Grid>,
    pub changes: Vec<Change>,
    source: Source,
}
impl Buffer {
    pub fn new(source: &Source, table: &Table, grid: Arc<Grid>) -> Result<Self> {
        ensure!(
            table.loaded && !table.view && table.transactional && !table.primary.is_empty(),
            tr::editable_only()
        );
        let request = &grid.request;
        let browse = request.browse.clone().context(tr::editable_only())?;
        ensure!(
            request.expected.is_some()
                && request.schema.is_none()
                && browse.request(source, table, request.limit)?.sql == request.sql,
            tr::edit_refresh()
        );
        let keys = table
            .primary
            .iter()
            .map(|name| {
                grid.columns
                    .iter()
                    .position(|v| v == name)
                    .context(tr::edit_key_missing())
            })
            .collect::<Result<Vec<_>>>()?;
        let target = Target {
            dialect: source.dialect(),
            schema: table.schema.clone(),
            name: table.name.clone(),
            qualified: source.table_name(&table.schema, &table.name),
            fields: table.fields.clone(),
            keys,
        };
        target.check_shape(&grid.columns, &table.primary)?;
        ensure!(
            grid.rows.iter().all(|r| r.len() == grid.columns.len()),
            tr::edit_refresh()
        );
        Ok(Self {
            source: source.clone(),
            original: grid,
            target,
            changes: vec![],
        })
    }
    pub fn change(&self, row: usize) -> Option<&Change> {
        self.changes.iter().find(|c| c.row == row)
    }
    pub fn writable(&self, row: usize, column: usize) -> bool {
        self.target.fields.get(column).is_some()
            && self.target.writable(column, self.is_insert(row))
            && match self.change(row) {
                Some(c) => c.action != Action::Delete,
                None => !self.is_insert(row),
            }
    }
    /// Merge a single cell into the row draft. An omitted insert column keeps
    /// its server default, which is distinct from NULL and an empty string.
    pub fn put_cell(&mut self, row: usize, column: usize, value: Cell) -> Result<()> {
        ensure!(self.writable(row, column), tr::edit_refresh());
        let mut values = self
            .change(row)
            .map(|c| c.values.clone())
            .unwrap_or_default();
        values.insert(column, value);
        self.put(Some(row), values)?;
        Ok(())
    }
    pub fn is_insert(&self, row: usize) -> bool {
        row >= self.original.rows.len()
    }
    fn check_key(&self, row: usize) -> Result<()> {
        let values = self
            .original
            .rows
            .get(row)
            .context(tr::edit_key_missing())?;
        ensure!(
            self.target
                .keys
                .iter()
                .all(|&i| values[i].kind != Kind::Null && !values[i].text.contains('\0')),
            tr::edit_key_missing()
        );
        Ok(())
    }
    pub fn put(&mut self, row: Option<usize>, mut values: BTreeMap<usize, Cell>) -> Result<usize> {
        let end = self.original.rows.len()
            + self
                .changes
                .iter()
                .filter(|c| c.action == Action::Insert)
                .count();
        let row = row.unwrap_or(end);
        let insert = self.is_insert(row);
        if insert {
            ensure!(row <= end, tr::edit_key_missing());
        } else {
            self.check_key(row)?;
        }
        let target = &self.target;
        for (&i, value) in &values {
            let field = target.fields.get(i).context(tr::edit_refresh())?;
            ensure!(target.writable(i, insert), tr::edit_generated(&field.name));
            ensure!(
                value.kind != Kind::Null || field.nullable,
                tr::edit_required(&field.name)
            );
            ensure!(!value.text.contains('\0'), tr::bad_value(&field.name));
        }
        if insert {
            for (i, f) in target.fields.iter().enumerate() {
                ensure!(
                    f.generated || f.nullable || f.defaulted || values.contains_key(&i),
                    tr::edit_required(&f.name)
                );
            }
        } else {
            values.retain(|&i, v| v != &self.original.rows[row][i]);
            if values.is_empty() {
                self.undo(row);
                return Ok(row);
            }
        }
        self.stage(Change {
            row,
            action: if insert {
                Action::Insert
            } else {
                Action::Update
            },
            values,
        });
        Ok(row)
    }
    fn stage(&mut self, change: Change) {
        if let Some(old) = self.changes.iter_mut().find(|c| c.row == change.row) {
            *old = change
        } else {
            self.changes.push(change)
        }
    }
    pub fn delete(&mut self, row: usize) -> Result<()> {
        if self.is_insert(row) {
            self.undo(row);
            return Ok(());
        }
        self.check_key(row)?;
        self.stage(Change {
            row,
            action: Action::Delete,
            values: BTreeMap::new(),
        });
        Ok(())
    }
    pub fn undo(&mut self, row: usize) {
        if let Some(i) = self.changes.iter().position(|c| c.row == row) {
            self.changes.remove(i);
            if self.is_insert(row) {
                for c in &mut self.changes {
                    if c.row > row {
                        c.row -= 1;
                    }
                }
            }
        }
    }
    // Untouched rows share their storage with the original page.
    pub fn page(&self) -> Arc<Grid> {
        if self.changes.is_empty() {
            return self.original.clone();
        }
        let mut grid = (*self.original).clone();
        for change in &self.changes {
            if change.action == Action::Delete {
                continue;
            }
            let mut row = if change.action == Action::Insert {
                vec![Cell::new("DEFAULT", Kind::Text); grid.columns.len()]
            } else {
                (*grid.rows[change.row]).clone()
            };
            for (&i, value) in &change.values {
                row[i] = value.clone()
            }
            if change.action == Action::Insert {
                grid.rows.push(Arc::new(row));
            } else {
                grid.rows[change.row] = Arc::new(row);
            }
        }
        Arc::new(grid)
    }

    pub fn plan(&self) -> Result<Plan> {
        ensure!(!self.changes.is_empty(), tr::edit_empty());
        let t = &self.target;
        let mut statements = Vec::with_capacity(self.changes.len());
        for change in &self.changes {
            let original = self.original.rows.get(change.row);
            let mut write = Sql::new(t.dialect);
            let mut lock = None;
            let name = &t.qualified;
            match change.action {
                Action::Insert => {
                    write.sql = if change.values.is_empty() {
                        if t.dialect.mysql() {
                            format!("INSERT INTO {name} () VALUES ()")
                        } else {
                            format!("INSERT INTO {name} DEFAULT VALUES")
                        }
                    } else {
                        let cols = change
                            .values
                            .keys()
                            .map(|&i| t.col(i))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let params = change
                            .values
                            .values()
                            .map(|v| write.bind(v))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("INSERT INTO {name} ({cols}) VALUES ({params})")
                    };
                }
                Action::Update | Action::Delete => {
                    self.check_key(change.row)?;
                    let row = original.context(tr::edit_key_missing())?;
                    let key = |s: &mut Sql| {
                        t.keys
                            .iter()
                            .map(|&i| format!("{} = {}", t.col(i), s.bind(&row[i])))
                            .collect::<Vec<_>>()
                            .join(" AND ")
                    };
                    let mut read = Sql::new(t.dialect);
                    let predicate = key(&mut read);
                    read.sql = match t.dialect {
                        Dialect::Ms => format!(
                            "SELECT * FROM {name} WITH (UPDLOCK, HOLDLOCK) WHERE {predicate}"
                        ),
                        Dialect::Sqlite => format!("SELECT * FROM {name} WHERE {predicate}"),
                        Dialect::Pg => {
                            // Match PostgreSQL's text protocol used in the original grid.
                            let columns=(0..t.fields.len()).map(|i|{
                                let col=t.col(i);
                                format!("CASE WHEN {col} IS NULL THEN NULL ELSE pg_catalog.format('%s', {col}) END")
                            }).collect::<Vec<_>>().join(", ");
                            format!("SELECT {columns} FROM {name} WHERE {predicate} FOR UPDATE")
                        }
                        _ => format!("SELECT * FROM {name} WHERE {predicate} FOR UPDATE"),
                    };
                    lock = Some((read, row.clone()));
                    write.sql = if change.action == Action::Delete {
                        format!("DELETE FROM {name} WHERE {}", key(&mut write))
                    } else {
                        ensure!(!change.values.is_empty(), tr::edit_empty());
                        let setters = change
                            .values
                            .iter()
                            .map(|(&i, v)| format!("{} = {}", t.col(i), write.bind(v)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("UPDATE {name} SET {setters} WHERE {}", key(&mut write))
                    };
                }
            }
            statements.push(Step { lock, write });
        }
        Ok(Plan {
            source: self.source.clone(),
            target: t.clone(),
            request: self.original.request.clone(),
            statements,
        })
    }
}

pub(super) struct Sql {
    pub sql: String,
    pub args: Vec<Cell>,
    dialect: Dialect,
}
impl Sql {
    fn new(dialect: Dialect) -> Self {
        Self {
            sql: String::new(),
            args: vec![],
            dialect,
        }
    }
    fn bind(&mut self, v: &Cell) -> String {
        if v.kind == Kind::Null {
            return "NULL".to_owned();
        }
        self.args.push(v.clone());
        let i = self.args.len();
        match self.dialect {
            Dialect::Pg => format!("${i}"),
            Dialect::Ms => format!("@P{i}"),
            _ => "?".to_owned(),
        }
    }
}
struct Step {
    lock: Option<(Sql, Arc<Vec<Cell>>)>,
    write: Sql,
}
pub struct Plan {
    source: Source,
    pub(super) target: Target,
    pub(super) request: Read,
    statements: Vec<Step>,
}
pub(super) trait Transaction {
    fn compare(&mut self, select: &Sql, original: &[Cell]) -> Result<bool>;
    fn write(&mut self, statement: &Sql) -> Result<u64>;
}
impl Plan {
    pub fn preview(&self) -> String {
        let mut text = String::new();
        for (i, step) in self.statements.iter().enumerate() {
            text.push_str(&format!("-- {}\n{};\n", i + 1, step.write.sql));
            for (idx, v) in step.write.args.iter().enumerate() {
                let value = match v.kind {
                    Kind::Null => "NULL".to_owned(),
                    Kind::Text => format!("{:?}", v.text),
                    _ => v.text.clone(),
                };
                text.push_str(&format!("-- [{}] {value}\n", idx + 1));
            }
            text.push('\n');
        }
        text
    }
    pub fn apply(&self) -> Result<usize> {
        crate::logging::operation(
            &self.source,
            "apply_changes",
            || {
                match &self.source {
                    Source::Demo(_) | Source::File(_) => sqlite::apply(&self.source, self)?,
                    Source::Postgres(_) => postgres::apply(&self.source, self)?,
                    Source::Server(profile) => profile.apply(self)?,
                };
                Ok(self.statements.len())
            },
            |n| *n,
        )
    }
    pub(super) fn run(&self, tx: &mut impl Transaction) -> Result<()> {
        for (i, step) in self.statements.iter().enumerate() {
            (|| -> Result<()> {
                if let Some((select, original)) = &step.lock {
                    ensure!(tx.compare(select, original)?, tr::edit_conflict());
                }
                let count = tx.write(&step.write)?;
                ensure!(count == 1, tr::edit_count(count));
                Ok(())
            })()
            .with_context(|| tr::edit_failure(i + 1))?;
        }
        Ok(())
    }
}

// Connection loss during COMMIT is different from a failure before COMMIT.
// Never resubmit the batch automatically when the outcome is unknown.
#[derive(Debug)]
pub struct Unconfirmed;
impl std::fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr::edit_commit_unknown())
    }
}
impl std::error::Error for Unconfirmed {}

pub(super) fn bytes(cell: &Cell) -> Result<Vec<u8>> {
    let hex = cell
        .text
        .strip_prefix("0x")
        .or_else(|| cell.text.strip_prefix("\\x"))
        .context(tr::edit_hex("HEX"))?;
    ensure!(
        hex.len().is_multiple_of(2) && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        tr::edit_hex("HEX")
    );
    Ok(hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let n = |b: u8| (b as char).to_digit(16).unwrap() as u8;
            n(pair[0]) * 16 + n(pair[1])
        })
        .collect())
}
