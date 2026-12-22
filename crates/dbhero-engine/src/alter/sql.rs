//! Render exclusively from the typed diff. Existing type/default text read
//! from catalogs is never spliced into a command without validation.
use super::{Column, Dialect, Draft, Index, Preview, Script, Snapshot, create, msg};
use Dialect::{Ms, Pg, Sqlite};
use anyhow::{Result, ensure};
use std::collections::{HashMap, HashSet};

fn name_key(d: Dialect, s: &str) -> String {
    if d == Pg {
        s.to_owned()
    } else {
        s.to_ascii_lowercase()
    }
}

fn column_type(snapshot: &Snapshot, raw: &str) -> Result<String> {
    let ty = create::ddl_type(snapshot.dialect, snapshot.strict, raw)?;
    if snapshot.dialect == Pg {
        // Do not invoke user-defined type input functions from an ALTER.
        let lower = ty.to_ascii_lowercase();
        let base = lower.trim_end_matches("[]").trim_end();
        let base = if let Some((name, args)) = base.split_once('(') {
            let Some(args) = args.strip_suffix(')') else {
                anyhow::bail!(msg::pg_type())
            };
            ensure!(
                args.split(',').count() <= 2
                    && args.split(',').all(|n| n.trim().parse::<u32>().is_ok()),
                msg::pg_type()
            );
            name.trim_end()
        } else {
            base
        };
        ensure!(
            matches!(
                base,
                "int"
                    | "integer"
                    | "smallint"
                    | "bigint"
                    | "int2"
                    | "int4"
                    | "int8"
                    | "decimal"
                    | "numeric"
                    | "real"
                    | "float"
                    | "float4"
                    | "float8"
                    | "double precision"
                    | "char"
                    | "character"
                    | "varchar"
                    | "character varying"
                    | "text"
                    | "bytea"
                    | "date"
                    | "time"
                    | "time with time zone"
                    | "time without time zone"
                    | "timetz"
                    | "timestamp"
                    | "timestamp with time zone"
                    | "timestamp without time zone"
                    | "timestamptz"
                    | "interval"
                    | "boolean"
                    | "bool"
                    | "uuid"
                    | "json"
                    | "jsonb"
                    | "xml"
                    | "inet"
                    | "cidr"
                    | "macaddr"
                    | "money"
                    | "bit"
                    | "bit varying"
                    | "varbit"
            ),
            msg::pg_type()
        );
    }
    Ok(ty)
}

// Parse a single literal. Treat doubled apostrophes as data, and reject
// ambiguous MySQL escapes independently of the server's current SQL mode.
pub(crate) fn literal(d: Dialect, raw: &str) -> Result<String> {
    let value = raw.trim();
    ensure!(
        value.len() <= 16_384 && !value.contains('\0'),
        msg::invalid_default()
    );
    if let Some(s) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        let decoded = s.replace("''", "'");
        ensure!(
            decoded.replace('\'', "''") == s && !(d.mysql() && s.contains('\\')),
            msg::invalid_default()
        );
        return Ok(if d == Ms || d == Pg && decoded.contains('\\') {
            d.text_literal(&decoded)
        } else {
            format!("'{s}'")
        });
    }
    let upper = value.to_ascii_uppercase();
    match upper.as_str() {
        "NULL" => return Ok(upper),
        "TRUE" | "FALSE" if d == Ms => return Ok(if upper == "TRUE" { "1" } else { "0" }.into()),
        "TRUE" | "FALSE" => return Ok(upper),
        "CURRENT_TIMESTAMP" if d != Sqlite => return Ok(upper),
        "CURRENT_DATE" | "CURRENT_TIME" if d == Pg => return Ok(upper),
        _ => {}
    }
    let number = value.strip_prefix(['+', '-']).unwrap_or(value);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    ensure!(
        digits(number)
            || number
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b)),
        msg::invalid_default()
    );
    Ok(value.to_owned())
}

fn default_value(d: Dialect, column: &Column) -> Result<Option<String>> {
    if column.default.trim().is_empty() {
        return Ok(None);
    }
    let value = literal(d, &column.default)?;
    ensure!(!column.not_null || value != "NULL", msg::null_default());
    Ok(Some(value))
}

fn definition(snapshot: &Snapshot, column: &Column) -> Result<String> {
    let d = snapshot.dialect;
    let name = create::ddl_ident(d, &column.name)?;
    let ty = column_type(snapshot, &column.data_type)?;
    let default = default_value(d, column)?;
    let mut definition = format!("{name} {ty}");
    if column.not_null {
        ensure!(d != Sqlite || default.is_some(), msg::sqlite_default());
        definition.push_str(" NOT NULL");
    } else if d == Ms || d.mysql() {
        definition.push_str(" NULL");
    }
    if let Some(default) = default {
        definition.push_str(" DEFAULT ");
        definition.push_str(&default);
    }
    Ok(definition)
}

struct Builder<'a> {
    old: &'a Snapshot,
    table: String,
    commands: Vec<String>,
    preview: Preview,
}

impl Builder<'_> {
    fn alter(&mut self, clause: String) {
        if self.old.dialect.mysql() {
            self.commands.push(clause);
        } else {
            self.commands
                .push(format!("ALTER TABLE {} {clause};", self.table));
        }
    }

    fn rename(&mut self, column: Option<&str>, new: &str) -> Result<()> {
        let d = self.old.dialect;
        let name = create::ddl_ident(d, new)?;
        if d == Ms {
            let (path, kind) = match column {
                Some(c) => (format!("{}.{c}", self.table), "COLUMN"),
                None => (self.table.clone(), "OBJECT"),
            };
            self.commands.push(format!(
                "EXEC sys.sp_rename {}, {}, N'{kind}';",
                d.text_literal(&path),
                d.text_literal(new)
            ));
        } else if let Some(column) = column {
            self.alter(format!("RENAME COLUMN {column} TO {name}"));
        } else if d.mysql() {
            let schema = create::ddl_ident(d, &self.old.id.schema)?;
            self.alter(format!("RENAME TO {schema}.{name}"));
        } else {
            self.alter(format!("RENAME TO {name}"));
        }
        Ok(())
    }

    fn drop_default(&mut self, old: &Column, name: &str) -> Result<()> {
        if self.old.dialect == Ms {
            let constraint = self
                .old
                .defaults
                .get(&old.name)
                .ok_or_else(|| anyhow::anyhow!(msg::locked()))?;
            self.alter(format!(
                "DROP CONSTRAINT {}",
                create::ddl_ident(Ms, constraint)?
            ));
        } else {
            self.alter(format!("ALTER COLUMN {name} DROP DEFAULT"));
        }
        Ok(())
    }

    fn modify(&mut self, old: &Column, new: &Column) -> Result<()> {
        let d = self.old.dialect;
        let name = create::ddl_ident(d, &old.name)?;
        let rename = old.name != new.name;
        let ty = old.data_type != new.data_type;
        let null = old.not_null != new.not_null;
        let default = old.default != new.default;
        ensure!(
            old.can_rename == new.can_rename
                && old.can_drop == new.can_drop
                && old.can_modify == new.can_modify
                && old.can_default == new.can_default,
            msg::locked()
        );
        ensure!(!rename || old.can_rename, msg::locked());
        ensure!(
            !(ty || null) || (old.can_modify && d != Sqlite),
            msg::locked()
        );
        ensure!(!default || (old.can_default && d != Sqlite), msg::locked());

        if d.mysql() && (ty || null || rename && default) {
            // CHANGE and MODIFY must restate *every* existing attribute.
            // The loader excludes non-round-trippable columns from this path.
            ensure!(old.can_modify, msg::locked());
            let definition = definition(self.old, new)?;
            self.alter(if rename {
                format!("CHANGE COLUMN {name} {definition}")
            } else {
                format!("MODIFY COLUMN {definition}")
            });
            return Ok(());
        }
        let value = if default {
            default_value(d, new)?
        } else {
            None
        };
        if default && !old.default.is_empty() && (d == Ms || ty || value.is_none()) {
            self.drop_default(old, &name)?;
        }
        if d == Ms && (ty || null) {
            let ty = column_type(self.old, &new.data_type)?;
            let nullable = if new.not_null { "NOT NULL" } else { "NULL" };
            self.alter(format!("ALTER COLUMN {name} {ty} {nullable}"));
        } else if d == Pg {
            if ty {
                self.alter(format!(
                    "ALTER COLUMN {name} TYPE {}",
                    column_type(self.old, &new.data_type)?
                ));
            }
            if null {
                let action = if new.not_null { "SET" } else { "DROP" };
                self.alter(format!("ALTER COLUMN {name} {action} NOT NULL"));
            }
        }
        if let Some(value) = value {
            self.alter(if d == Ms {
                format!("ADD DEFAULT {value} FOR {name}")
            } else if d.mysql() && value == "CURRENT_TIMESTAMP" {
                format!("ALTER COLUMN {name} SET DEFAULT ({value})")
            } else {
                format!("ALTER COLUMN {name} SET DEFAULT {value}")
            });
        }
        if rename {
            self.rename(Some(&name), &new.name)?;
        }
        Ok(())
    }

    fn drop_index(&mut self, index: &Index) -> Result<()> {
        ensure!(self.old.can_index && index.can_drop, msg::locked());
        let d = self.old.dialect;
        let name = create::ddl_ident(d, &index.name)?;
        if d.mysql() {
            self.alter(format!("DROP INDEX {name}"));
        } else if d == Ms {
            self.commands
                .push(format!("DROP INDEX {name} ON {};", self.table));
        } else {
            let schema = create::ddl_ident(d, &self.old.id.schema)?;
            self.commands.push(format!("DROP INDEX {schema}.{name};"));
        }
        Ok(())
    }

    fn add_index(&mut self, index: &Index, names: &HashSet<&str>) -> Result<()> {
        ensure!(self.old.can_index, msg::denied());
        let d = self.old.dialect;
        let name = create::ddl_ident(d, &index.name)?;
        ensure!(
            !(d == Sqlite && index.name.to_ascii_lowercase().starts_with("sqlite_")
                || d.mysql() && index.name.eq_ignore_ascii_case("PRIMARY")),
            msg::locked()
        );
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        ensure!(!index.columns.is_empty(), msg::index_columns());
        for column in &index.columns {
            ensure!(
                names.contains(column.as_str()) && seen.insert(column),
                msg::index_columns()
            );
            fields.push(create::ddl_ident(d, column)?);
        }
        let fields = fields.join(", ");
        let unique = if index.unique { "UNIQUE " } else { "" };
        if d.mysql() {
            self.alter(format!("ADD {unique}INDEX {name} ({fields})"));
        } else if d == Sqlite {
            let schema = create::ddl_ident(d, &self.old.id.schema)?;
            let table = create::ddl_ident(d, &self.old.id.name)?;
            self.commands.push(format!(
                "CREATE {unique}INDEX {schema}.{name} ON {table} ({fields});"
            ));
        } else {
            self.commands.push(format!(
                "CREATE {unique}INDEX {name} ON {} ({fields});",
                self.table
            ));
        }
        Ok(())
    }

    fn warn(&mut self, text: &str, names: &[&str]) {
        if !names.is_empty() {
            self.preview
                .warnings
                .push(format!("{text} · {}", names.join(", ")));
        }
    }

    fn build(mut self) -> Script {
        if self.old.dialect.mysql() && !self.commands.is_empty() {
            let clauses = self.commands.join(",\n    ");
            self.commands = vec![format!("ALTER TABLE {}\n    {clauses};", self.table)];
            self.preview.warnings.push(msg::implicit().into());
        }
        self.preview.sql = self.commands.join("\n\n");
        Script {
            statements: self.commands,
            preview: self.preview,
        }
    }
}

pub(super) fn render(draft: &Draft) -> Result<Script> {
    let old = &draft.original;
    let d = old.dialect;
    ensure!(create::supports(d, &old.id.schema), msg::unsupported());
    let mut b = Builder {
        old,
        table: old.table()?,
        commands: vec![],
        preview: Preview::default(),
    };
    if !draft.changed() {
        return Ok(b.build());
    }
    ensure!(old.can_alter, msg::denied());
    ensure!(!draft.columns.is_empty(), msg::one_column());
    b.preview.warnings.push(msg::locks().into());
    b.preview.warnings.push(msg::dependencies().into());
    b.warn(
        msg::affected(),
        &old.dependencies
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );

    let old_pk: Vec<String> = old
        .primary_key
        .as_ref()
        .map(|(_, columns)| columns.clone())
        .unwrap_or_else(|| {
            old.columns
                .iter()
                .filter(|c| c.primary)
                .map(|c| c.name.clone())
                .collect()
        });
    let new_pk: Vec<String> = draft
        .columns
        .iter()
        .filter(|c| c.primary)
        .map(|c| c.name.clone())
        .collect();
    // Compare by column identity so renaming a key column is not a key change.
    let new_pk_identity: Vec<String> = draft
        .columns
        .iter()
        .filter(|c| c.primary)
        .map(|c| match c.original {
            Some(i) => old.columns[i].name.clone(),
            None => c.name.clone(),
        })
        .collect();
    let pk_changed = {
        let mut before = old_pk.clone();
        let mut after = new_pk_identity;
        before.sort();
        after.sort();
        before != after
    };
    if pk_changed {
        ensure!(old.can_primary, msg::locked());
        if !old_pk.is_empty() {
            let name = old
                .primary_key
                .as_ref()
                .map(|(name, _)| name.as_str())
                .unwrap_or("");
            if d.mysql() {
                b.alter("DROP PRIMARY KEY".into());
            } else {
                ensure!(!name.is_empty() && name != "PRIMARY", msg::locked());
                b.alter(format!("DROP CONSTRAINT {}", create::ddl_ident(d, name)?));
            }
            b.preview.changes += 1;
        }
    }

    let existing = old
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| (name_key(d, &c.name), i))
        .collect::<HashMap<_, _>>();
    let mut retained = HashSet::new();
    let mut names = HashSet::new();
    let mut next = 0;
    for c in &draft.columns {
        create::ddl_ident(d, &c.name)?;
        let key = name_key(d, &c.name);
        ensure!(
            existing.get(&key).is_none_or(|&i| c.original == Some(i)) && names.insert(key),
            "{} · {}",
            msg::duplicate(),
            c.name
        );
        if let Some(i) = c.original {
            ensure!(i >= next && i < old.columns.len(), msg::reorder());
            next = i + 1;
            retained.insert(i);
        } else {
            ensure!(!c.primary || old.can_primary, msg::locked());
            next = old.columns.len();
        }
    }

    let mut indexes = HashSet::new();
    let mut index_names = HashSet::new();
    for index in &draft.indexes {
        ensure!(
            index_names.insert(name_key(d, &index.name)),
            "{} · {}",
            msg::duplicate(),
            index.name
        );
        if let Some(i) = index.original {
            ensure!(
                old.indexes.get(i) == Some(index) && indexes.insert(i),
                msg::locked()
            );
        }
    }
    let mut lost_indexes = vec![];
    for (i, index) in old.indexes.iter().enumerate() {
        if !indexes.contains(&i) {
            b.drop_index(index)?;
            b.preview.changes += 1;
            lost_indexes.push(index.name.as_str());
        }
    }
    b.warn(msg::drop_index(), &lost_indexes);

    let mut conversions = vec![];
    let mut required = false;
    let mut no_default = false;
    for c in &draft.columns {
        if let Some(i) = c.original {
            let original = &old.columns[i];
            if original == c {
                continue;
            }
            // A primary key membership change is a table constraint, not a
            // column definition change.
            let mut definition = c.clone();
            definition.primary = original.primary;
            if &definition == original {
                continue;
            }
            b.modify(original, c)?;
            if original.data_type != c.data_type {
                conversions.push(original.name.as_str());
            }
            required |= !original.not_null && c.not_null;
        } else {
            let add = if d == Ms { "ADD" } else { "ADD COLUMN" };
            b.alter(format!("{add} {}", definition(old, c)?));
            no_default |= c.not_null && c.default.trim().is_empty();
        }
        b.preview.changes += 1;
    }
    b.warn(msg::conversion(), &conversions);
    if required {
        b.preview.warnings.push(msg::required().into());
    }
    if no_default {
        b.preview.warnings.push(msg::no_default().into());
    }

    let mut lost = vec![];
    for (i, c) in old.columns.iter().enumerate() {
        if retained.contains(&i) {
            continue;
        }
        ensure!(c.can_drop && (!c.primary || pk_changed), msg::locked());
        ensure!(
            !indexes
                .iter()
                .any(|&i| old.indexes[i].uses(&c.name, &old.index_dependencies)),
            "{} · {}",
            msg::dependent_index(),
            c.name
        );
        let name = create::ddl_ident(d, &c.name)?;
        if d == Ms && !c.default.is_empty() {
            b.drop_default(c, &name)?;
        }
        b.alter(format!("DROP COLUMN {name}"));
        lost.push(c.name.as_str());
        b.preview.changes += 1;
    }
    b.warn(msg::loss(), &lost);
    b.preview.destructive = !lost.is_empty() || !lost_indexes.is_empty() || !conversions.is_empty();

    let names = draft.columns.iter().map(|c| c.name.as_str()).collect();
    let mut unique = false;
    for index in draft.indexes.iter().filter(|i| i.original.is_none()) {
        b.add_index(index, &names)?;
        unique |= index.unique;
        b.preview.changes += 1;
    }
    if unique {
        b.preview.warnings.push(msg::unique().into());
    }

    if pk_changed && !new_pk.is_empty() {
        let mut fields = Vec::with_capacity(new_pk.len());
        for name in &new_pk {
            fields.push(create::ddl_ident(d, name)?);
        }
        // SQL Server rejects a nullable column in a new primary key. The
        // other dialects set NOT NULL implicitly, but keep the draft explicit
        // where the column allows it so a reload matches what was edited.
        if d == Ms {
            for c in draft.columns.iter().filter(|c| c.primary && !c.not_null) {
                let name = create::ddl_ident(d, &c.name)?;
                let ty = column_type(old, &c.data_type)?;
                b.alter(format!("ALTER COLUMN {name} {ty} NOT NULL"));
            }
        }
        b.alter(format!("ADD PRIMARY KEY ({})", fields.join(", ")));
        b.preview.changes += 1;
    }

    if draft.name != old.id.name {
        ensure!(old.can_rename, msg::denied());
        ensure!(
            !(d == Sqlite && draft.name.to_ascii_lowercase().starts_with("sqlite_")
                || d == Ms && draft.name.starts_with('#')),
            msg::unsupported()
        );
        b.rename(None, &draft.name)?;
        b.preview.changes += 1;
    }
    ensure!(b.preview.changes > 0, msg::locked());
    Ok(b.build())
}
