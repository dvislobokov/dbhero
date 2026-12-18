use super::{Column, Design, ForeignKey, Grant, Index, fragments, msg};
use crate::{db::quote, editor::Dialect};
use anyhow::{Result, bail, ensure};
use std::{collections::HashSet, fmt::Write};

pub(super) fn ident(name: &str) -> Result<String> {
    ensure!(!name.trim().is_empty(), msg::name());
    // PostgreSQL would truncate overlong names and could end up resolving
    // a reference or a grant to another object.
    ensure!(
        name.len() <= 63 && !name.chars().any(char::is_control),
        msg::bad_name()
    );
    Ok(quote(name))
}

fn comment(on: &str, text: &str) -> Result<String> {
    ensure!(!text.contains('\0'), msg::comment());
    Ok(format!(
        "COMMENT ON {on} IS {};",
        Dialect::Pg.text_literal(text)
    ))
}

fn fields(names: &[String], available: Option<&HashSet<&str>>) -> Result<String> {
    ensure!(!names.is_empty(), msg::list());
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for name in names {
        let quoted = ident(name)?;
        ensure!(seen.insert(name), msg::repeated_column(name));
        if let Some(available) = available {
            ensure!(available.contains(name.as_str()), msg::unknown_column(name));
        }
        items.push(quoted);
    }
    Ok(format!("({})", items.join(", ")))
}

fn constraint<'a>(name: &'a str, seen: &mut HashSet<&'a str>) -> Result<String> {
    if name.is_empty() {
        return Ok(String::new());
    }
    ensure!(seen.insert(name), msg::duplicate_name(name));
    Ok(format!("CONSTRAINT {} ", ident(name)?))
}

fn timing(deferrable: bool, deferred: bool) -> Result<&'static str> {
    match (deferrable, deferred) {
        (false, true) => bail!(msg::deferred()),
        (false, false) => Ok(""),
        (true, false) => Ok(" DEFERRABLE"),
        (true, true) => Ok(" DEFERRABLE INITIALLY DEFERRED"),
    }
}

fn section<T>(label: String, build: impl FnOnce() -> Result<T>) -> Result<T> {
    build().map_err(|e| anyhow::anyhow!("{label} · {e}"))
}

impl Column {
    fn definition(&self) -> Result<String> {
        let ty = fragments::data_type(&self.data_type)?;
        let mut sql = format!("{} {ty}", ident(&self.name)?);
        let id = self.identity.trim().to_ascii_uppercase();
        let def = self.default.trim();
        let generated = self.generated.trim();
        ensure!(
            [id.as_str(), def, generated]
                .iter()
                .filter(|s| !s.is_empty())
                .count()
                <= 1,
            msg::type_conflict()
        );
        if !id.is_empty() {
            ensure!(
                matches!(id.as_str(), "ALWAYS" | "BY DEFAULT")
                    && matches!(
                        ty.to_ascii_lowercase().as_str(),
                        "smallint" | "integer" | "int" | "bigint" | "int2" | "int4" | "int8"
                    ),
                msg::identity()
            );
            write!(sql, " GENERATED {id} AS IDENTITY")?;
        } else if !generated.is_empty() {
            write!(
                sql,
                " GENERATED ALWAYS AS ({}) STORED",
                fragments::expression(generated)?
            )?;
        } else if !def.is_empty() {
            write!(sql, " DEFAULT ({})", fragments::expression(def)?)?;
        }
        if self.not_null {
            sql.push_str(" NOT NULL")
        }
        Ok(sql)
    }
}

impl ForeignKey {
    fn definition(&self, design: &Design, columns: &HashSet<&str>) -> Result<String> {
        let schema = if self.ref_schema.is_empty() {
            &design.schema
        } else {
            &self.ref_schema
        };
        let mut sql = format!(
            "FOREIGN KEY {} REFERENCES {}.{}",
            fields(&self.columns, Some(columns))?,
            ident(schema)?,
            ident(&self.ref_table)?
        );
        if !self.ref_columns.is_empty() {
            ensure!(
                self.ref_columns.len() == self.columns.len(),
                msg::foreign_arity()
            );
            let local =
                (schema == &design.schema && self.ref_table == design.name).then_some(columns);
            write!(sql, " {}", fields(&self.ref_columns, local)?)?;
        }
        for (event, action) in [("UPDATE", &self.on_update), ("DELETE", &self.on_delete)] {
            let action = action.trim().to_ascii_uppercase();
            if action.is_empty() {
                continue;
            }
            ensure!(
                matches!(
                    action.as_str(),
                    "NO ACTION" | "RESTRICT" | "CASCADE" | "SET NULL" | "SET DEFAULT"
                ),
                msg::foreign_action()
            );
            write!(sql, " ON {event} {action}")?;
        }
        sql.push_str(timing(self.deferrable, self.initially_deferred)?);
        Ok(sql)
    }
}

impl Index {
    fn statement(&self, table: &str, columns: &HashSet<&str>) -> Result<String> {
        let mut sql = if self.unique {
            "CREATE UNIQUE INDEX"
        } else {
            "CREATE INDEX"
        }
        .to_owned();
        if !self.name.is_empty() {
            write!(sql, " {}", ident(&self.name)?)?;
        }
        write!(sql, " ON {table}")?;
        if !self.method.is_empty() {
            write!(sql, " USING {}", ident(&self.method)?)?;
        }
        write!(sql, " {}", fields(&self.columns, Some(columns))?)?;
        if !self.include.is_empty() {
            for name in &self.include {
                ensure!(!self.columns.contains(name), msg::repeated_column(name))
            }
            write!(sql, " INCLUDE {}", fields(&self.include, Some(columns))?)?;
        }
        if !self.predicate.trim().is_empty() {
            write!(sql, " WHERE ({})", fragments::expression(&self.predicate)?)?;
        }
        sql.push(';');
        Ok(sql)
    }
}

impl Grant {
    fn statement(&self, table: &str) -> Result<String> {
        let role = if self.role == "PUBLIC" {
            ensure!(!self.grant_option, msg::public_option());
            self.role.clone()
        } else {
            ident(&self.role)?
        };
        ensure!(!self.privileges.is_empty(), msg::privilege());
        let mut privileges = Vec::new();
        for p in &self.privileges {
            let item = p.trim().to_ascii_uppercase();
            ensure!(
                matches!(
                    item.as_str(),
                    "SELECT"
                        | "INSERT"
                        | "UPDATE"
                        | "DELETE"
                        | "TRUNCATE"
                        | "REFERENCES"
                        | "TRIGGER"
                ) || (item == "ALL" && self.privileges.len() == 1),
                msg::privilege()
            );
            ensure!(!privileges.contains(&item), msg::privilege());
            privileges.push(item);
        }
        let grant = if self.grant_option {
            " WITH GRANT OPTION"
        } else {
            ""
        };
        Ok(format!(
            "GRANT {} ON TABLE {table} TO {role}{grant};",
            privileges.join(", ")
        ))
    }
}

impl Design {
    pub(super) fn pg_statements(&self) -> Result<Vec<String>> {
        let table = format!("{}.{}", ident(&self.schema)?, ident(&self.name)?);
        ensure!(!self.columns.is_empty(), msg::missing_column());
        let mut columns = HashSet::new();
        let mut defs = Vec::new();
        for (i, c) in self.columns.iter().enumerate() {
            ensure!(
                columns.insert(c.name.as_str()),
                msg::duplicate_column(&c.name)
            );
            defs.push(section(msg::column(i + 1), || c.definition())?);
        }
        let mut constraints = HashSet::new();
        let mut relations = HashSet::from([self.name.as_str()]);
        ensure!(
            self.keys.iter().filter(|k| k.primary).count() <= 1,
            msg::one_pk()
        );
        for (i, k) in self.keys.iter().enumerate() {
            defs.push(section(msg::key(i + 1), || {
                if !k.name.is_empty() {
                    ensure!(relations.insert(&k.name), msg::duplicate_name(&k.name))
                }
                let prefix = constraint(&k.name, &mut constraints)?;
                let kind = if k.primary { "PRIMARY KEY" } else { "UNIQUE" };
                Ok(format!(
                    "{prefix}{kind} {}{}",
                    fields(&k.columns, Some(&columns))?,
                    timing(k.deferrable, k.initially_deferred)?
                ))
            })?);
        }
        for (i, fk) in self.foreign_keys.iter().enumerate() {
            defs.push(section(msg::foreign(i + 1), || {
                let prefix = constraint(&fk.name, &mut constraints)?;
                Ok(format!("{prefix}{}", fk.definition(self, &columns)?))
            })?);
        }
        for (i, c) in self.checks.iter().enumerate() {
            defs.push(section(msg::check(i + 1), || {
                let prefix = constraint(&c.name, &mut constraints)?;
                Ok(format!(
                    "{prefix}CHECK ({})",
                    fragments::expression(&c.expression)?
                ))
            })?);
        }
        let persistence = if self.unlogged { "UNLOGGED " } else { "" };
        let mut sql = format!(
            "CREATE {persistence}TABLE {table} (\n    {}\n)",
            defs.join(",\n    ")
        );
        sql.push_str(&fragments::partition(self)?);
        if !self.access_method.is_empty() {
            write!(sql, "\nUSING {}", ident(&self.access_method)?)?;
        }
        if !self.storage.trim().is_empty() {
            sql.push_str(&fragments::storage(&self.storage)?);
        }
        if !self.tablespace.is_empty() {
            write!(sql, "\nTABLESPACE {}", ident(&self.tablespace)?)?;
        }
        sql.push(';');

        let mut result = vec![sql];
        if !self.comment.is_empty() {
            result.push(comment(&format!("TABLE {table}"), &self.comment)?);
        }
        for c in &self.columns {
            if !c.comment.is_empty() {
                result.push(comment(
                    &format!("COLUMN {table}.{}", quote(&c.name)),
                    &c.comment,
                )?);
            }
        }
        for (i, index) in self.indexes.iter().enumerate() {
            result.push(section(msg::index(i + 1), || {
                if !index.name.is_empty() {
                    ensure!(
                        relations.insert(&index.name),
                        msg::duplicate_name(&index.name)
                    )
                }
                index.statement(&table, &columns)
            })?);
        }
        for (i, grant) in self.grants.iter().enumerate() {
            result.push(section(msg::grant(i + 1), || grant.statement(&table))?);
        }
        // Ownership transfer can revoke our own rights. Do it last.
        if !self.owner.is_empty() {
            result.push(format!(
                "ALTER TABLE {table} OWNER TO {};",
                ident(&self.owner)?
            ));
        }
        Ok(result)
    }
}
