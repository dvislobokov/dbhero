//! Table edits are local until an explicit, single-transaction commit.
//! A plan is bound to the exact source and page it came from. Its statements
//! are constructed here, never from SQL supplied by a console or a form.
use super::*;
use crate::editor::Dialect;
use std::{collections::BTreeMap, sync::Arc};
mod postgres;
mod sqlite;
mod values;
pub use values::{Editor, JsonRoot};
#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: String,
    pub editor: Editor,
    pub nullable: bool,
    pub generated: bool,
    pub defaulted: bool,
}
impl Field {
    pub fn parse(&self, value: &str, dialect: Dialect) -> Result<Cell> {
        ensure!(!value.contains('\0'), tr::bad_value(&self.name));
        if self.editor != Editor::Plain {
            let cell = Cell::new(value, Kind::Text);
            self.check_value(&cell)?;
            return Ok(cell);
        }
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
                    _ => return Ok(Cell::new(value, Kind::Text)),
                };
                Ok(Cell::new(text, Kind::Bool))
            }
            "smallint" | "int" | "integer" | "bigint" | "tinyint" | "mediumint" | "int2"
            | "int4" | "int8" => {
                let s = value.trim();
                // Preserve unfamiliar literals. The database decides which
                // implicit casts and constraints apply at execution time.
                if s.parse::<i128>().is_err()
                    || (dialect == Dialect::Sqlite && s.parse::<i64>().is_err())
                {
                    return Ok(Cell::new(value, Kind::Text));
                }
                Ok(Cell::new(s, Kind::Number))
            }
            "real" | "numeric" | "decimal" | "double" | "float" | "float4" | "float8" => {
                let s = value.trim();
                if !s.parse::<f64>().is_ok_and(f64::is_finite) {
                    return Ok(Cell::new(value, Kind::Text));
                }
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

pub fn read_only_reason(table: &Table) -> Option<&'static str> {
    if table.view {
        Some(tr::edit_view_only())
    } else if !table.loaded || table.fields.is_empty() {
        Some(tr::edit_refresh())
    } else if !table.transactional {
        Some(tr::editable_only())
    } else {
        None
    }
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

    // Both the locking read and the write use the same original values,
    // including when the draft changes a key. SQLite permits nullable PKs.
    fn predicate(&self, sql: &mut Sql, row: &[Cell]) -> Result<String> {
        ensure!(
            row.len() == self.fields.len() && !row.is_empty(),
            tr::edit_refresh()
        );
        let by_key = !self.keys.is_empty() && self.keys.iter().all(|&i| row[i].kind != Kind::Null);
        let mut terms = Vec::new();
        for (i, value) in row.iter().enumerate() {
            if by_key && !self.keys.contains(&i) {
                continue;
            }
            let col = self.col(i);
            if value.kind == Kind::Null {
                terms.push(format!("{col} IS NULL"));
                continue;
            }
            let param = sql.bind(value);
            let field = &self.fields[i];
            terms.push(match self.dialect {
                // Some types (json, xml) have no equality operator. Compare
                // the same text representation returned by the grid reader.
                Dialect::Pg if !by_key && value.kind == Kind::Text => {
                    format!("({col} IS NOT NULL AND pg_catalog.format('%s', {col}) = {param})")
                }
                Dialect::Ms
                    if matches!(
                        field.ty.to_ascii_lowercase().as_str(),
                        "xml" | "text" | "ntext"
                    ) =>
                {
                    format!("CONVERT(nvarchar(max), {col}) = {param}")
                }
                Dialect::Ms if field.ty.eq_ignore_ascii_case("image") => {
                    format!("CONVERT(varbinary(max), {col}) = {param}")
                }
                d if d.mysql() && field.ty.eq_ignore_ascii_case("json") => {
                    format!("CAST({col} AS BINARY) = CAST({param} AS BINARY)")
                }
                _ => format!("{col} = {param}"),
            });
        }
        ensure!(!terms.is_empty(), tr::edit_refresh());
        Ok(terms.join(" AND "))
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
        if let Some(reason) = read_only_reason(table) {
            bail!(reason);
        }
        let request = &grid.request;
        let browse = request.browse.clone().context(tr::edit_table_only())?;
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
        column < self.target.fields.len()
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
        }
        let target = &self.target;
        for (&i, value) in &values {
            let field = target.fields.get(i).context(tr::edit_refresh())?;
            field.check_value(value)?;
        }
        if !insert {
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
                    let row = original.context(tr::edit_key_missing())?;
                    let mut read = Sql::new(t.dialect);
                    let predicate = t.predicate(&mut read, row)?;
                    read.sql = match t.dialect {
                        Dialect::Ms => format!(
                            "SELECT TOP (2) * FROM {name} WITH (UPDLOCK, HOLDLOCK) WHERE {predicate}"
                        ),
                        Dialect::Sqlite => {
                            format!("SELECT * FROM {name} WHERE {predicate} LIMIT 2")
                        }
                        Dialect::Pg => {
                            // Match PostgreSQL's text protocol used in the original grid.
                            let columns=(0..t.fields.len()).map(|i|{
                                let col=t.col(i);
                                format!("CASE WHEN {col} IS NULL THEN NULL ELSE pg_catalog.format('%s', {col}) END")
                            }).collect::<Vec<_>>().join(", ");
                            format!(
                                "SELECT {columns} FROM {name} WHERE {predicate} LIMIT 2 FOR UPDATE"
                            )
                        }
                        _ => format!("SELECT * FROM {name} WHERE {predicate} LIMIT 2 FOR UPDATE"),
                    };
                    lock = Some((read, row.clone()));
                    write.sql = if change.action == Action::Delete {
                        format!("DELETE FROM {name} WHERE {}", t.predicate(&mut write, row)?)
                    } else {
                        ensure!(!change.values.is_empty(), tr::edit_empty());
                        let setters = change
                            .values
                            .iter()
                            .map(|(&i, v)| format!("{} = {}", t.col(i), write.bind(v)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!(
                            "UPDATE {name} SET {setters} WHERE {}",
                            t.predicate(&mut write, row)?
                        )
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
                    Source::Driver(_) | Source::DuckDb(_) => bail!(tr::editable_only()),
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
            .with_context(|| FailedChange(i + 1))?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct FailedChange(pub usize);
impl std::fmt::Display for FailedChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&tr::edit_failure(self.0))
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
