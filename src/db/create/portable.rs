//! SQLite, SQL Server and InnoDB renderings of the same table design.
//! MySQL and MariaDB commit DDL implicitly, so every index and comment must
//! be part of the one CREATE TABLE. SQLite and SQL Server use a transaction.
use super::{Column, Design, Dialect, ForeignKey, Index, Key, fragments, msg};
use Dialect::{Maria, Ms, Mysql, Sqlite};
use anyhow::{Result, bail, ensure};
use sqlparser::dialect::{Dialect as ParserDialect, MySqlDialect};
use std::{collections::HashSet, fmt::Write};
mod expr;
#[cfg(test)]
mod tests;
mod types;
pub(super) use types::column_type;

// MySqlDialect expands versioned comments into ordinary tokens. Keep every
// comment visible so both the form and the execution guard can reject it.
// Backslashes are rejected independently of the server's SQL mode.
#[derive(Debug)]
pub(in crate::db) struct MySqlDdl;

impl ParserDialect for MySqlDdl {
    fn is_identifier_start(&self, ch: char) -> bool {
        MySqlDialect {}.is_identifier_start(ch)
    }
    fn is_identifier_part(&self, ch: char) -> bool {
        MySqlDialect {}.is_identifier_part(ch)
    }
    fn is_delimited_identifier_start(&self, ch: char) -> bool {
        MySqlDialect {}.is_delimited_identifier_start(ch)
    }
    fn supports_hash_comment(&self) -> bool {
        true
    }
}

pub(super) fn ident(d: Dialect, name: &str) -> Result<String> {
    ensure!(!name.trim().is_empty(), msg::name());
    let ok = match d {
        Sqlite => true,
        Ms => name.encode_utf16().count() <= 128,
        Mysql | Maria => {
            name.chars().count() <= 64
                && name.chars().all(|c| u32::from(c) <= 0xffff)
                && !name.ends_with(' ')
                && !name.contains('\\')
        }
        _ => false,
    };
    ensure!(
        ok && !name.chars().any(char::is_control),
        msg::portable_name(d.label())
    );
    Ok(d.ident(name, true))
}

fn comment(d: Dialect, value: &str, limit: usize) -> Result<String> {
    ensure!(d.mysql(), msg::unsupported(d.label(), "COMMENT"));
    ensure!(!value.contains('\0'), msg::comment());
    ensure!(!value.contains('\\'), msg::mysql_literal());
    ensure!(value.chars().count() <= limit, msg::mysql_comment(limit));
    Ok(format!("'{}'", value.replace('\'', "''")))
}

fn field<T>(label: String, result: Result<T>) -> Result<T> {
    result.map_err(|e| anyhow::anyhow!("{label} · {e}"))
}

fn names(d: Dialect, values: &[String], available: Option<&HashSet<String>>) -> Result<String> {
    ensure!(!values.is_empty(), msg::list());
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for name in values {
        let key = name.to_ascii_lowercase();
        ensure!(
            available.is_none_or(|cols| cols.contains(&key)),
            msg::unknown_column(name)
        );
        ensure!(seen.insert(key), msg::repeated_column(name));
        result.push(ident(d, name)?);
    }
    Ok(format!("({})", result.join(", ")))
}

fn prefix(d: Dialect, name: &str) -> Result<String> {
    if name.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!("CONSTRAINT {} ", ident(d, name)?))
    }
}

fn column(design: &Design, c: &Column, pk: Option<&Key>) -> Result<String> {
    let d = design.dialect;
    let id = c.identity.trim().to_ascii_uppercase();
    let generated = c.generated.trim();
    let default = c.default.trim();
    ensure!(
        [id.as_str(), generated, default]
            .iter()
            .filter(|v| !v.is_empty())
            .count()
            <= 1,
        msg::type_conflict()
    );
    let primary = pk.is_some_and(|k| k.columns.iter().any(|n| n.eq_ignore_ascii_case(&c.name)));
    let mut sql = ident(d, &c.name)?;
    if d == Ms && !generated.is_empty() {
        ensure!(c.data_type.trim().is_empty(), msg::generated_type());
        write!(sql, " AS ({}) PERSISTED", expr::expression(d, generated)?)?;
    } else {
        write!(
            sql,
            " {}",
            column_type(design, &c.data_type, !id.is_empty())?
        )?;
        if !generated.is_empty() {
            ensure!(!primary, msg::generated_key());
            ensure!(
                d != Maria || !c.not_null,
                msg::unsupported(d.label(), "STORED NOT NULL")
            );
            write!(
                sql,
                " GENERATED ALWAYS AS ({}) STORED",
                expr::expression(d, generated)?
            )?;
        }
    }
    if !id.is_empty() {
        match d {
            Sqlite => {
                let Some(pk) =
                    pk.filter(|k| primary && k.columns.len() == 1 && id == "AUTOINCREMENT")
                else {
                    bail!(msg::sqlite_identity())
                };
                write!(sql, " {}PRIMARY KEY AUTOINCREMENT", prefix(d, &pk.name)?)?;
            }
            Ms => {
                ensure!(id == "IDENTITY", msg::ms_identity());
                sql.push_str(" IDENTITY(1,1)");
            }
            Mysql | Maria => {
                let indexed = design
                    .keys
                    .iter()
                    .map(|k| &k.columns)
                    .chain(design.indexes.iter().map(|i| &i.columns))
                    .any(|columns| {
                        columns
                            .first()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&c.name))
                    });
                ensure!(id == "AUTO_INCREMENT" && indexed, msg::my_identity());
            }
            _ => unreachable!(),
        }
    }
    if c.not_null || d == Ms && (primary || !id.is_empty()) {
        sql.push_str(" NOT NULL")
    } else if d == Ms && generated.is_empty() {
        sql.push_str(" NULL")
    }
    if d.mysql() && !id.is_empty() {
        sql.push_str(" AUTO_INCREMENT")
    }
    if !default.is_empty() {
        write!(sql, " DEFAULT ({})", expr::expression(d, default)?)?;
    }
    if !c.comment.is_empty() {
        write!(sql, " COMMENT {}", comment(d, &c.comment, 1024)?)?;
    }
    Ok(sql)
}

fn foreign(design: &Design, fk: &ForeignKey, available: &HashSet<String>) -> Result<String> {
    let d = design.dialect;
    let schema = if fk.ref_schema.is_empty() {
        &design.schema
    } else {
        &fk.ref_schema
    };
    let mut sql = format!(
        "{}FOREIGN KEY {} REFERENCES ",
        prefix(d, &fk.name)?,
        names(d, &fk.columns, Some(available))?
    );
    if d == Sqlite {
        ensure!(
            schema.eq_ignore_ascii_case(&design.schema),
            msg::sqlite_ref()
        );
    } else {
        write!(sql, "{}.", ident(d, schema)?)?;
    }
    sql.push_str(&ident(d, &fk.ref_table)?);
    ensure!(
        !d.mysql() || !fk.ref_columns.is_empty(),
        msg::ref_explicit()
    );
    if !fk.ref_columns.is_empty() {
        ensure!(
            fk.ref_columns.len() == fk.columns.len(),
            msg::foreign_arity()
        );
        let local = (schema == &design.schema && fk.ref_table == design.name).then_some(available);
        write!(sql, " {}", names(d, &fk.ref_columns, local)?)?;
    }
    for (event, action) in [("UPDATE", &fk.on_update), ("DELETE", &fk.on_delete)] {
        let action = action.trim().to_ascii_uppercase();
        if action.is_empty() {
            continue;
        }
        let allowed = match action.as_str() {
            "NO ACTION" | "CASCADE" | "SET NULL" => true,
            "RESTRICT" => d != Ms,
            "SET DEFAULT" => !d.mysql(),
            _ => false,
        };
        ensure!(allowed, msg::unsupported(d.label(), &action));
        write!(sql, " ON {event} {action}")?;
    }
    ensure!(!fk.initially_deferred || fk.deferrable, msg::deferred());
    if fk.deferrable {
        ensure!(d == Sqlite, msg::unsupported(d.label(), "DEFERRABLE"));
        sql.push_str(if fk.initially_deferred {
            " DEFERRABLE INITIALLY DEFERRED"
        } else {
            " DEFERRABLE"
        });
    }
    Ok(sql)
}

fn index(
    design: &Design,
    index: &Index,
    table: &str,
    name: &str,
    available: &HashSet<String>,
) -> Result<String> {
    let d = design.dialect;
    let name = ident(d, name)?;
    let method = index.method.trim();
    ensure!(
        method.is_empty() || d.mysql() && method.eq_ignore_ascii_case("BTREE"),
        msg::unsupported(d.label(), "USING")
    );
    let unique = if index.unique { "UNIQUE " } else { "" };
    let fields = names(d, &index.columns, Some(available))?;
    let mut sql = match d {
        Sqlite => format!(
            "CREATE {unique}INDEX {}.{name} ON {} {fields}",
            ident(d, &design.schema)?,
            ident(d, &design.name)?
        ),
        Ms => format!("CREATE {unique}INDEX {name} ON {table} {fields}"),
        _ => format!(
            "{unique}INDEX {name}{} {fields}",
            if method.is_empty() {
                ""
            } else {
                " USING BTREE"
            }
        ),
    };
    if !index.include.is_empty() {
        ensure!(d == Ms, msg::unsupported(d.label(), "INCLUDE"));
        for name in &index.include {
            ensure!(
                !index.columns.iter().any(|n| n.eq_ignore_ascii_case(name)),
                msg::repeated_column(name)
            );
        }
        write!(
            sql,
            " INCLUDE {}",
            names(d, &index.include, Some(available))?
        )?;
    }
    if !index.predicate.trim().is_empty() {
        ensure!(!d.mysql(), msg::unsupported(d.label(), "WHERE"));
        write!(sql, " WHERE ({})", expr::expression(d, &index.predicate)?)?;
    }
    Ok(sql)
}

fn validate(design: &Design) -> Result<()> {
    let d = design.dialect;
    ensure!(
        matches!(d, Sqlite | Ms | Mysql | Maria),
        msg::unsupported(d.label(), "CREATE TABLE")
    );
    for (used, option) in [
        (design.unlogged, "UNLOGGED"),
        (!design.storage.trim().is_empty(), "WITH"),
        (
            !design.partition_by.trim().is_empty() || !design.partition_key.trim().is_empty(),
            "PARTITION BY",
        ),
        (!design.tablespace.is_empty(), "TABLESPACE"),
        (!design.access_method.is_empty(), "USING"),
        (!design.owner.is_empty(), "OWNER"),
        (!design.grants.is_empty(), "GRANT"),
        (d != Sqlite && design.strict, "STRICT"),
        (d != Sqlite && design.without_rowid, "WITHOUT ROWID"),
        (
            design
                .keys
                .iter()
                .any(|k| k.deferrable || k.initially_deferred),
            "DEFERRABLE",
        ),
    ] {
        ensure!(!used, msg::unsupported(d.label(), option));
    }
    ensure!(
        !(d == Ms && design.name.starts_with('#')
            || d == Sqlite && design.name.to_ascii_lowercase().starts_with("sqlite_")),
        msg::auto_name()
    );
    ensure!(!design.columns.is_empty(), msg::missing_column());
    ensure!(
        design.columns.iter().any(|c| c.generated.trim().is_empty()),
        msg::ordinary_column()
    );
    ensure!(
        design
            .columns
            .iter()
            .filter(|c| !c.identity.trim().is_empty())
            .count()
            <= 1,
        msg::one_identity()
    );
    ensure!(
        design.keys.iter().filter(|k| k.primary).count() <= 1,
        msg::one_pk()
    );
    Ok(())
}

pub(super) fn statements(design: &Design) -> Result<Vec<String>> {
    validate(design)?;
    let d = design.dialect;
    let table = format!("{}.{}", ident(d, &design.schema)?, ident(d, &design.name)?);
    let pk = design.keys.iter().find(|k| k.primary);
    ensure!(
        !design.without_rowid || pk.is_some(),
        msg::without_primary()
    );
    let inline_pk = d == Sqlite && design.columns.iter().any(|c| !c.identity.trim().is_empty());
    let mut available = HashSet::new();
    let mut defs = Vec::new();
    for (i, c) in design.columns.iter().enumerate() {
        ensure!(
            available.insert(c.name.to_ascii_lowercase()),
            msg::duplicate_column(&c.name)
        );
        defs.push(field(msg::column(i + 1), column(design, c, pk))?);
    }
    let mut reserved = HashSet::new();
    for name in design
        .keys
        .iter()
        .map(|k| &k.name)
        .chain(design.foreign_keys.iter().map(|fk| &fk.name))
        .chain(design.checks.iter().map(|c| &c.name))
        .chain(design.indexes.iter().map(|i| &i.name))
        .filter(|n| !n.is_empty())
    {
        ensure!(
            reserved.insert(name.to_ascii_lowercase()),
            msg::duplicate_name(name)
        );
    }
    for (i, key) in design.keys.iter().enumerate() {
        if key.primary && inline_pk {
            continue;
        }
        let kind = if key.primary { "PRIMARY KEY" } else { "UNIQUE" };
        let fields = field(msg::key(i + 1), names(d, &key.columns, Some(&available)))?;
        defs.push(format!("{}{kind} {fields}", prefix(d, &key.name)?));
    }
    for (i, fk) in design.foreign_keys.iter().enumerate() {
        defs.push(field(msg::foreign(i + 1), foreign(design, fk, &available))?);
    }
    for (i, check) in design.checks.iter().enumerate() {
        let value = field(msg::check(i + 1), expr::expression(d, &check.expression))?;
        defs.push(format!("{}CHECK ({value})", prefix(d, &check.name)?));
    }

    let mut tail = Vec::new();
    let mut next = 1;
    let stem = if d == Sqlite {
        design.name.clone()
    } else {
        design.name.chars().take(40).collect()
    };
    for (i, item) in design.indexes.iter().enumerate() {
        let name = if item.name.is_empty() {
            loop {
                let generated = format!("ix_{stem}_{next}");
                next += 1;
                if reserved.insert(generated.to_ascii_lowercase()) {
                    break generated;
                }
            }
        } else {
            item.name.clone()
        };
        let sql = field(
            msg::index(i + 1),
            index(design, item, &table, &name, &available),
        )?;
        if d.mysql() {
            defs.push(sql)
        } else {
            tail.push(format!("{sql};"))
        }
    }
    let mut sql = format!("CREATE TABLE {table} (\n    {}\n)", defs.join(",\n    "));
    if d.mysql() {
        sql.push_str(" ENGINE=InnoDB")
    }
    if !design.comment.is_empty() {
        write!(sql, " COMMENT={}", comment(d, &design.comment, 2048)?)?;
    }
    if design.strict {
        sql.push_str(" STRICT")
    }
    if design.without_rowid {
        sql.push_str(if design.strict {
            ", WITHOUT ROWID"
        } else {
            " WITHOUT ROWID"
        })
    }
    sql.push(';');
    Ok(std::iter::once(sql).chain(tail).collect())
}
