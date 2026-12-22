//! Table designer. All identifiers are raw names, not quoted SQL.
//! An empty string selects the server default for optional fields.
use super::{Source, pg};
use anyhow::{Result, ensure};
use dbhero_core::Dialect;
mod fragments;
mod messages;
mod portable;
pub(crate) use portable::MySqlDdl;
mod sql;
mod sqlite;
pub use sqlite::new_file;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod tests;
use messages as msg;

pub(super) fn ddl_ident(dialect: Dialect, name: &str) -> Result<String> {
    if dialect == Dialect::Pg {
        sql::ident(name)
    } else {
        portable::ident(dialect, name)
    }
}

pub(super) fn ddl_type(dialect: Dialect, strict: bool, raw: &str) -> Result<String> {
    if dialect == Dialect::Pg {
        return fragments::data_type(raw).map(str::to_owned);
    }
    let design = Design {
        dialect,
        strict,
        ..Default::default()
    };
    portable::column_type(&design, raw, false)
}

pub fn supports(dialect: Dialect, schema: &str) -> bool {
    if schema.trim().is_empty() || !dialect.supports_table_design() {
        return false;
    }
    match dialect {
        Dialect::Pg => !schema.starts_with("pg_") && schema != "information_schema",
        Dialect::Sqlite => schema == "main",
        Dialect::Mysql | Dialect::Maria => !matches!(
            schema.to_ascii_lowercase().as_str(),
            "information_schema" | "performance_schema" | "mysql" | "sys"
        ),
        Dialect::Ms => !matches!(
            schema.to_ascii_lowercase().as_str(),
            "sys" | "information_schema" | "guest"
        ),
        _ => false,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Design {
    pub dialect: Dialect,
    pub schema: String,
    pub name: String,
    pub comment: String,
    pub unlogged: bool,
    pub strict: bool,
    pub without_rowid: bool,
    pub partition_by: String,  // "" | RANGE | LIST | HASH
    pub partition_key: String, // SQL, e.g. created_at or id, store_id
    pub storage: String,       // e.g. fillfactor=80, autovacuum_enabled=true
    pub access_method: String,
    pub tablespace: String,
    pub owner: String,
    pub columns: Vec<Column>,
    pub keys: Vec<Key>,
    pub foreign_keys: Vec<ForeignKey>,
    pub indexes: Vec<Index>,
    pub checks: Vec<Check>,
    pub grants: Vec<Grant>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub data_type: String, // e.g. numeric(12,2), varchar(32)[], public.status
    pub not_null: bool,
    pub default: String,   // SQL expression
    pub identity: String,  // PG ALWAYS/BY DEFAULT, AUTOINCREMENT, AUTO_INCREMENT or IDENTITY
    pub generated: String, // SQL expression, GENERATED ALWAYS AS (...) STORED
    pub comment: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Key {
    pub name: String,  // optional
    pub primary: bool, // false = unique
    pub columns: Vec<String>,
    pub deferrable: bool,
    pub initially_deferred: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForeignKey {
    pub name: String, // optional
    pub columns: Vec<String>,
    pub ref_schema: String, // defaults to the current schema
    pub ref_table: String,
    pub ref_columns: Vec<String>, // empty = referenced primary key
    pub on_update: String,        // "" | NO ACTION | RESTRICT | CASCADE | SET NULL | SET DEFAULT
    pub on_delete: String,
    pub deferrable: bool,
    pub initially_deferred: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    pub name: String, // optional
    pub unique: bool,
    pub method: String, // e.g. btree or gin
    pub columns: Vec<String>,
    pub include: Vec<String>,
    pub predicate: String, // optional SQL expression for WHERE
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    pub name: String, // optional
    pub expression: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grant {
    pub role: String,            // PUBLIC = pseudo-role
    pub privileges: Vec<String>, // SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER, ALL
    pub grant_option: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub can_create: bool,
    pub types: Vec<String>,
    pub roles: Vec<String>,
    pub tablespaces: Vec<String>,
    pub access_methods: Vec<String>,
    pub index_methods: Vec<String>,
}

#[derive(Debug)]
pub struct Unconfirmed;
impl std::fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(msg::commit())
    }
}
impl std::error::Error for Unconfirmed {}

impl Design {
    fn statements(&self) -> Result<Vec<String>> {
        ensure!(
            supports(self.dialect, &self.schema),
            msg::no_create(&self.schema)
        );
        ensure!(
            self.dialect == Dialect::Sqlite || !(self.strict || self.without_rowid),
            msg::denied()
        );
        if self.dialect == Dialect::Pg {
            self.pg_statements()
        } else {
            portable::statements(self)
        }
    }

    /// This path runs on keystrokes and never opens a database connection.
    pub fn sql(&self) -> Result<String> {
        Ok(self.statements()?.join("\n\n"))
    }

    /// The exact same statements as the preview, rebuilt from the submitted
    /// model. No user-supplied SQL buffer can be passed to this method.
    pub fn apply(&self, source: &Source) -> Result<()> {
        ensure!(self.dialect == source.dialect(), msg::denied());
        let statements = self.statements()?;
        crate::logging::operation(
            source,
            "create_table",
            || match source {
                Source::Demo(_) | Source::File(_) => sqlite::apply(source, &statements),
                Source::Server(profile) => profile.create_table(&self.schema, &statements),
                Source::Driver(_) => anyhow::bail!(msg::no_create(&self.schema)),
                #[cfg(feature = "duckdb")]
                Source::DuckDb(_) => anyhow::bail!(msg::no_create(&self.schema)),
                Source::Postgres(_) => self.apply_pg(source, &statements),
            },
            |_| statements.len(),
        )
    }

    fn apply_pg(&self, source: &Source, statements: &[String]) -> Result<()> {
        let mut conn = pg::connect(source)?;
        let mut tx = conn.build_transaction().read_only(false).start()?;
        tx.batch_execute(
            "SET LOCAL lock_timeout='5s'; SET LOCAL search_path TO pg_catalog;
                              SET LOCAL standard_conforming_strings=on",
        )?;
        let allowed = tx
            .query_opt(CAN_CREATE, &[&self.schema])?
            .is_some_and(|row| row.get::<_, bool>(0));
        ensure!(allowed, msg::no_create(&self.schema));

        for sql in statements {
            // A prepared command can contain only one statement. Even a
            // malformed expression cannot add a second command or COMMIT.
            if let Err(e) = tx.execute(sql.as_str(), &[]) {
                if e.code() == Some(&postgres::error::SqlState::INSUFFICIENT_PRIVILEGE) {
                    return Err(anyhow::Error::new(e).context(msg::denied()));
                }
                return Err(e.into());
            }
        }
        if let Err(e) = tx.commit() {
            if e.as_db_error().is_some() {
                return Err(e.into());
            }
            return Err(anyhow::Error::new(e).context(Unconfirmed));
        }
        Ok(())
    }
}

const CAN_CREATE: &str = "SELECT has_schema_privilege(n.oid,'CREATE') AND NOT pg_is_in_recovery()
    FROM pg_namespace n WHERE n.nspname=$1 AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'";

impl Options {
    pub fn load(source: &Source, schema: &str) -> Result<Self> {
        if !supports(source.dialect(), schema) {
            return Ok(Self::default());
        }
        crate::logging::operation(
            source,
            "create_options",
            || match source {
                Source::Demo(_) | Source::File(_) => sqlite::options(source),
                Source::Server(profile) => profile.create_options(schema),
                Source::Driver(_) => Ok(Self::default()),
                #[cfg(feature = "duckdb")]
                Source::DuckDb(_) => Ok(Self::default()),
                Source::Postgres(_) => Self::pg_options(source, schema),
            },
            |options| options.types.len(),
        )
    }

    fn pg_options(source: &Source, schema: &str) -> Result<Self> {
        let mut conn = pg::connect(source)?;
        let mut tx = conn.build_transaction().read_only(true).start()?;
        tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
        // format_type qualifies and escapes non-system types. The same
        // search path is used when executing the generated script.
        let row = tx.query_one(&format!(r#"
                SELECT COALESCE(({CAN_CREATE}),false),
                    ARRAY(SELECT format_type(t.oid,NULL)
                          FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace
                          WHERE (t.typtype IN ('b','d','e','r','m')
                            OR (t.typtype='c' AND EXISTS (SELECT 1 FROM pg_class c
                                WHERE c.oid=t.typrelid AND c.relkind='c')))
                            AND (n.nspname='pg_catalog' OR (n.nspname !~ '^pg_' AND n.nspname<>'information_schema'))
                            AND t.typisdefined AND NOT EXISTS (SELECT 1 FROM pg_type a WHERE a.typarray=t.oid)
                            AND has_schema_privilege(n.oid,'USAGE') AND has_type_privilege(t.oid,'USAGE')
                          ORDER BY n.nspname=$1 DESC, n.nspname='pg_catalog' DESC, n.nspname, t.typname),
                    ARRAY(SELECT rolname::text FROM pg_roles ORDER BY rolname),
                    ARRAY(SELECT spcname::text FROM pg_tablespace WHERE spcname <> 'pg_global'
                          AND has_tablespace_privilege(oid,'CREATE') ORDER BY spcname),
                    ARRAY(SELECT amname::text FROM pg_am WHERE amtype='t' ORDER BY amname),
                    ARRAY(SELECT amname::text FROM pg_am WHERE amtype='i' ORDER BY amname)
                "#), &[&schema])?;
        let options = Self {
            can_create: row.try_get(0)?,
            types: row.try_get(1)?,
            roles: row.try_get(2)?,
            tablespaces: row.try_get(3)?,
            access_methods: row.try_get(4)?,
            index_methods: row.try_get(5)?,
        };
        tx.rollback()?;
        Ok(options)
    }
}
