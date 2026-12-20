//! Shared types without I/O: the SQL dialect, identifier and literal quoting.
#![allow(clippy::needless_return)]
use std::fmt::Write as _;

pub mod i18n;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Dialect {
    #[default]
    Pg,
    Sqlite,
    DuckDb,
    Ms,
    Mysql,
    Maria,
    ClickHouse,
    Cassandra,
    Mongo,
    Redis,
}
use Dialect::*;
impl Dialect {
    pub fn highlight_language(self) -> &'static str {
        match self {
            Self::Mongo => "javascript",
            Self::Redis => "redis",
            _ => "sql",
        }
    }
    pub fn console_label(self) -> &'static str {
        match self {
            Self::Cassandra => "CQL",
            Self::Mongo => "MQL",
            Self::Redis => "Redis",
            _ => "SQL",
        }
    }

    pub fn script_extension(self) -> &'static str {
        match self {
            Self::Cassandra => "cql",
            Self::Mongo => "js",
            Self::Redis => "redis",
            _ => "sql",
        }
    }

    pub fn default_script(self) -> &'static str {
        match self {
            Self::Mongo => "db.getCollectionNames();",
            Self::Redis => "SCAN 0 COUNT 100",
            Self::Cassandra => "SELECT release_version, cluster_name FROM system.local;",
            _ => "SELECT 1;",
        }
    }

    pub fn has_placeholders(self) -> bool {
        !matches!(self, Self::Mongo | Self::Redis)
    }

    pub fn checks_syntax(self) -> bool {
        !matches!(self, Self::Mongo | Self::Redis)
    }

    pub fn can_format(self) -> bool {
        !matches!(self, Self::Mongo | Self::Redis)
    }

    pub fn flat_schema(self) -> bool {
        matches!(
            self,
            Self::Mysql
                | Self::Maria
                | Self::ClickHouse
                | Self::Cassandra
                | Self::Mongo
                | Self::Redis
        )
    }

    pub fn supports_table_design(self) -> bool {
        !matches!(
            self,
            Self::DuckDb | Self::ClickHouse | Self::Cassandra | Self::Mongo | Self::Redis
        )
    }

    pub fn mysql(self) -> bool {
        matches!(self, Mysql | Maria)
    }
    pub fn label(self) -> &'static str {
        match self {
            Pg => "PostgreSQL",
            Sqlite => "SQLite",
            DuckDb => "DuckDB",
            Ms => "SQL Server",
            Mysql => "MySQL",
            Maria => "MariaDB",
            ClickHouse => "ClickHouse",
            Cassandra => "Cassandra",
            Mongo => "MongoDB",
            Redis => "Redis",
        }
    }
    pub fn ident(self, name: &str, force: bool) -> String {
        if self == Mongo {
            return serde_json::Value::from(name).to_string();
        }
        let bare = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if !force
            && bare
            && (!matches!(self, Pg | Cassandra) || !name.bytes().any(|c| c.is_ascii_uppercase()))
            && !matches!(
                name.to_ascii_uppercase().as_str(),
                "SELECT"
                    | "FROM"
                    | "JOIN"
                    | "GROUP"
                    | "ORDER"
                    | "WHERE"
                    | "BY"
                    | "TABLE"
                    | "COLUMN"
                    | "USER"
                    | "LIMIT"
                    | "HAVING"
                    | "KEY"
                    | "DATABASE"
                    | "AS"
                    | "WITH"
                    | "NULL"
                    | "PRIMARY"
                    | "INDEX"
                    | "DEFAULT"
                    | "CHECK"
                    | "RETURNING"
                    | "CASE"
                    | "UNION"
                    | "END"
                    | "VALUES"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "IN"
                    | "ON"
                    | "OFFSET"
                    | "INSERT"
                    | "UPDATE"
                    | "DELETE"
                    | "ALL"
                    | "DISTINCT"
                    | "INTO"
                    | "WINDOW"
                    | "TRUE"
                    | "FALSE"
                    | "WHEN"
                    | "ASC"
                    | "DESC"
                    | "IS"
                    | "BETWEEN"
                    | "LIKE"
                    | "REFERENCES"
                    | "CONSTRAINT"
                    | "ALTER"
                    | "CREATE"
                    | "DROP"
            )
        {
            return name.into();
        }
        match self {
            Ms => format!("[{}]", name.replace(']', "]]")),
            Mysql | Maria => format!("`{}`", name.replace('`', "``")),
            ClickHouse => format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`")),
            _ => crate::quote(name),
        }
    }
}

impl Dialect {
    // Always return a single literal, independent of the server's backslash mode.
    pub fn text_literal(self, value: &str) -> String {
        match self {
            Self::Mysql | Self::Maria => {
                let mut out = String::from("CONVERT(X'");
                for b in value.bytes() {
                    let _ = write!(out, "{b:02x}");
                }
                out.push_str("' USING utf8mb4)");
                out
            }
            Self::Pg => format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''")),
            Self::ClickHouse => format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'")),
            Self::Ms => format!("N'{}'", value.replace('\'', "''")),
            _ => format!("'{}'", value.replace('\'', "''")),
        }
    }
}

/// Quote an identifier with double quotes, doubling embedded quotes.
pub fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::{Dialect, quote};

    #[test]
    fn identifiers_and_literals_are_quoted_per_dialect() {
        assert_eq!(quote("a\"b"), "\"a\"\"b\"");
        assert_eq!(Dialect::Pg.ident("Mixed", false), "\"Mixed\"");
        assert_eq!(Dialect::Pg.ident("plain", false), "plain");
        assert_eq!(Dialect::Ms.ident("select", false), "[select]");
        assert_eq!(Dialect::Mysql.ident("a`b", true), "`a``b`");
        assert_eq!(Dialect::Mongo.ident("key", true), "\"key\"");
        assert_eq!(Dialect::Pg.text_literal("it's\\"), "E'it''s\\\\'");
        assert_eq!(Dialect::Ms.text_literal("it's"), "N'it''s'");
        assert_eq!(Dialect::Sqlite.text_literal("it's"), "'it''s'");
        assert_eq!(
            Dialect::Mysql.text_literal("a"),
            "CONVERT(X'61' USING utf8mb4)"
        );
    }
}
