//! Table structure editor. A draft contains catalog objects and raw names.
//! The confirmation screen and the write path both render the same draft.
//! No editable SQL text or connection credentials are part of the model.
use super::{Source, create, diagram::TableId, server};
use anyhow::{Result, ensure};
use dbhero_core::Dialect;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(super) mod msg;
mod pg;
mod sql;
pub(super) use sql::literal;
#[cfg(test)]
mod server_tests;
mod sqlite;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Column {
    /// Index in Snapshot::columns. New columns have no original.
    pub original: Option<usize>,
    pub name: String,
    pub data_type: String,
    pub not_null: bool,
    pub default: String,
    pub primary: bool,
    pub can_rename: bool,
    pub can_drop: bool,
    /// Type and nullability. Changing a default is a separate capability.
    pub can_modify: bool,
    pub can_default: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    pub original: Option<usize>,
    pub name: String,
    /// Catalog names for existing indexes, final names for new ones.
    pub columns: Vec<String>,
    pub unique: bool,
    pub can_drop: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub dialect: Dialect,
    pub id: TableId,
    pub columns: Vec<Column>,
    pub indexes: Vec<Index>,
    pub can_alter: bool,
    pub can_rename: bool,
    pub can_index: bool,
    /// Primary key changes are rendered as table-level ADD/DROP constraints.
    /// SQLite needs a table rebuild, so its snapshot keeps this false.
    pub can_primary: bool,
    /// Constraint name (empty or "PRIMARY" when the dialect has no name) and
    /// the key columns in key order.
    pub(super) primary_key: Option<(String, Vec<String>)>,
    // Catalog details that cannot be edited still matter for stale drafts.
    pub(super) revision: Vec<String>,
    pub(super) dependencies: BTreeSet<String>,
    pub(super) defaults: BTreeMap<String, String>, // SQL Server constraint names
    // Columns referenced only by an expression or partial index predicate.
    index_dependencies: BTreeMap<String, Vec<String>>,
    strict: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub original: Snapshot,
    pub name: String,
    pub columns: Vec<Column>,
    pub indexes: Vec<Index>,
    target: [u8; 32],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub sql: String,
    pub changes: usize,
    pub warnings: Vec<String>,
    pub destructive: bool,
}

/// Only this module can construct the commands passed to the drivers.
pub(super) struct Script {
    statements: Vec<String>,
    preview: Preview,
}

impl Script {
    pub(super) fn commands(&self) -> &[String] {
        &self.statements
    }
}

const STRICT: &[&str] = &["INTEGER", "TEXT", "REAL", "BLOB", "INT", "ANY"];

pub fn types(dialect: Dialect) -> &'static [&'static str] {
    if !dialect.supports_table_design() {
        return &[];
    }
    match dialect {
        Dialect::Pg => &[
            "integer",
            "bigint",
            "smallint",
            "text",
            "varchar(255)",
            "boolean",
            "numeric(18,2)",
            "real",
            "double precision",
            "date",
            "time",
            "timestamp",
            "timestamptz",
            "interval",
            "uuid",
            "json",
            "jsonb",
            "bytea",
        ],
        Dialect::Sqlite => &[
            "INTEGER",
            "TEXT",
            "REAL",
            "BLOB",
            "INT",
            "ANY",
            "NUMERIC",
            "BOOLEAN",
            "DATE",
            "DATETIME",
            "DECIMAL(10,2)",
            "VARCHAR(255)",
        ],
        Dialect::Mysql | Dialect::Maria => server::MY_TYPES,
        Dialect::Ms => server::MS_TYPES,
        _ => &[],
    }
}

fn target(source: &Source, id: &TableId) -> [u8; 32] {
    let mut hash = Sha256::new();
    match source {
        Source::Demo(demo) => hash.update(&demo.uri),
        Source::File(path) => hash.update(path.as_os_str().as_encoded_bytes()),
        #[cfg(feature = "duckdb")]
        Source::DuckDb(path) => {
            hash.update(b"duckdb");
            hash.update(path.as_os_str().as_encoded_bytes())
        }
        Source::Postgres(profile) => profile.hash_source(&mut hash),
        Source::Server(profile) => profile.hash_source(&mut hash),
        Source::Driver(profile) => profile.hash_source(&mut hash),
    }
    for value in [&id.schema, &id.name] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    hash.finalize().into()
}

impl Snapshot {
    pub(super) fn new(dialect: Dialect, id: &TableId, allowed: bool) -> Self {
        Self {
            dialect,
            id: id.clone(),
            can_alter: allowed,
            can_rename: allowed,
            can_index: allowed,
            ..Default::default()
        }
    }

    pub(super) fn table(&self) -> Result<String> {
        let schema = create::ddl_ident(self.dialect, &self.id.schema)?;
        let name = create::ddl_ident(self.dialect, &self.id.name)?;
        Ok(format!("{schema}.{name}"))
    }

    // A DROP must never silently remove a key or part of a constraint.
    pub(super) fn protect(&mut self, column: &str, dependency: &str) {
        self.dependencies.insert(dependency.to_owned());
        let folded = self.dialect == Dialect::Sqlite || self.dialect.mysql();
        if let Some(c) = self
            .columns
            .iter_mut()
            .find(|c| c.name == column || folded && c.name.eq_ignore_ascii_case(column))
        {
            c.can_drop = false;
            c.can_modify = false;
        }
    }

    fn finish(mut self) -> Self {
        for (i, index) in self.indexes.iter_mut().enumerate() {
            index.original = Some(i);
            index.can_drop &= self.can_index;
        }
        for (i, column) in self.columns.iter_mut().enumerate() {
            column.original = Some(i);
            column.can_rename &= self.can_alter;
            column.can_modify &= self.can_alter && !column.primary;
            column.can_default &= self.can_alter && !column.primary;
            column.can_drop &= self.can_alter
                && (!column.primary || self.can_primary)
                && !self
                    .indexes
                    .iter()
                    .any(|idx| !idx.can_drop && idx.uses(&column.name, &self.index_dependencies));
        }
        self
    }

    pub(super) fn verify(&self, current: Snapshot) -> Result<()> {
        ensure!(current.can_alter, msg::denied());
        ensure!(*self == current.finish(), msg::stale());
        Ok(())
    }
}

impl Index {
    fn uses(&self, name: &str, dependencies: &BTreeMap<String, Vec<String>>) -> bool {
        self.columns.iter().any(|c| c == name)
            || dependencies
                .get(&self.name)
                .is_some_and(|cols| cols.iter().any(|c| c == name))
    }
}

impl Draft {
    pub fn load(source: &Source, id: &TableId) -> Result<Self> {
        let dialect = source.dialect();
        ensure!(create::supports(dialect, &id.schema), msg::unsupported());
        create::ddl_ident(dialect, &id.schema)?;
        create::ddl_ident(dialect, &id.name)?;
        crate::logging::operation(
            source,
            "alter_options",
            || {
                let original = match source {
                    Source::Demo(_) | Source::File(_) => sqlite::load(source, id)?,
                    Source::Postgres(_) => pg::load(source, id)?,
                    Source::Server(profile) => profile.load_alter(id)?,
                    Source::Driver(_) => anyhow::bail!(msg::unsupported()),
                    #[cfg(feature = "duckdb")]
                    Source::DuckDb(_) => anyhow::bail!(msg::unsupported()),
                }
                .finish();
                Ok(Self {
                    name: id.name.clone(),
                    columns: original.columns.clone(),
                    indexes: original.indexes.clone(),
                    original,
                    target: target(source, id),
                })
            },
            |draft| draft.columns.len(),
        )
    }

    pub fn types(&self) -> &'static [&'static str] {
        if self.original.strict {
            STRICT
        } else {
            types(self.original.dialect)
        }
    }

    pub fn changed(&self) -> bool {
        self.name != self.original.id.name
            || self.columns != self.original.columns
            || self.indexes != self.original.indexes
    }

    pub fn preview(&self) -> Result<Preview> {
        Ok(sql::render(self)?.preview)
    }

    /// Catch stale drafts before the confirmation page. The writer also
    /// verifies the snapshot on its own connection immediately before DDL.
    pub fn preflight(&self, source: &Source) -> Result<String> {
        let sql = self.preview()?.sql;
        self.check_target(source)?;
        let current = Self::load(source, &self.original.id)?;
        ensure!(current.original.can_alter, msg::denied());
        ensure!(current.original == self.original, msg::stale());
        Ok(sql)
    }

    fn check_target(&self, source: &Source) -> Result<()> {
        ensure!(
            self.original.dialect == source.dialect()
                && self.target == target(source, &self.original.id),
            msg::stale()
        );
        Ok(())
    }

    pub fn apply(&self, source: &Source) -> Result<()> {
        self.check_target(source)?;
        let script = sql::render(self)?;
        ensure!(!script.statements.is_empty(), msg::empty());
        crate::logging::operation(
            source,
            "alter_table",
            || match source {
                Source::Demo(_) | Source::File(_) => sqlite::apply(source, &self.original, &script),
                Source::Postgres(_) => pg::apply(source, &self.original, &script),
                Source::Server(profile) => profile.apply_alter(&self.original, &script),
                Source::Driver(_) => anyhow::bail!(msg::unsupported()),
                #[cfg(feature = "duckdb")]
                Source::DuckDb(_) => anyhow::bail!(msg::unsupported()),
            },
            |_| script.preview.changes,
        )
    }
}
