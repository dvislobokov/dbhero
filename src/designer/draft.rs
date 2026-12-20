use super::messages as msg;
use dbhero_editor::Dialect;
use dbhero_engine::create::{Check, Column, Design, ForeignKey, Grant, Index, Key};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(super) enum Group {
    #[default]
    Table,
    Columns,
    Keys,
    Foreign,
    Indexes,
    Checks,
    Grants,
}
use Group::*;
const GROUPS: [Group; 6] = [Columns, Keys, Foreign, Indexes, Checks, Grants];

pub(super) fn groups(dialect: Dialect) -> impl Iterator<Item = Group> {
    GROUPS
        .into_iter()
        .filter(move |g| *g != Grants || dialect == Dialect::Pg)
}

pub(super) fn actions(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::Ms => &["NO ACTION", "CASCADE", "SET NULL", "SET DEFAULT"],
        Dialect::Mysql | Dialect::Maria => &["NO ACTION", "RESTRICT", "CASCADE", "SET NULL"],
        _ => &[
            "NO ACTION",
            "RESTRICT",
            "CASCADE",
            "SET NULL",
            "SET DEFAULT",
        ],
    }
}

pub(super) fn auto_increment_allowed(d: &Design, i: usize) -> bool {
    let c = &d.columns[i];
    if !c.identity.is_empty() {
        // Keep the control available to undo an invalid value after changing
        // the key, type, or WITHOUT ROWID.
        return true;
    }
    if d.columns.iter().any(|other| !other.identity.is_empty()) || !c.default.is_empty() {
        return false;
    }
    d.dialect != Dialect::Sqlite
        || (!d.without_rowid
            && c.data_type.trim().eq_ignore_ascii_case("INTEGER")
            && d.keys
                .iter()
                .any(|k| k.primary && k.columns.as_slice() == std::slice::from_ref(&c.name)))
}

// Values that only apply to the inactive kind of column are kept in the
// draft, never in the Design passed to the SQL generator.
#[derive(Default)]
pub(super) struct ColumnDraft {
    pub computed: bool,
    inactive: Column,
}

impl ColumnDraft {
    pub fn accepts_primary(&self, dialect: Dialect) -> bool {
        !self.computed || matches!(dialect, Dialect::Pg | Dialect::Ms)
    }

    pub fn set_computed(&mut self, d: &mut Design, i: usize, on: bool) {
        use std::mem::swap;
        if self.computed == on {
            return;
        }
        self.computed = on;
        let c = &mut d.columns[i];
        swap(&mut self.inactive.generated, &mut c.generated);
        swap(&mut self.inactive.identity, &mut c.identity);
        swap(&mut self.inactive.default, &mut c.default);
        if d.dialect == Dialect::Ms {
            swap(&mut self.inactive.data_type, &mut c.data_type);
        }
        if matches!(d.dialect, Dialect::Ms | Dialect::Maria) {
            swap(&mut self.inactive.not_null, &mut c.not_null);
        }
    }
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Table => msg::table(),
            Columns => msg::columns(),
            Keys => msg::keys(),
            Foreign => msg::foreign_keys(),
            Indexes => msg::indexes(),
            Checks => msg::checks(),
            Grants => msg::grants(),
        }
    }

    pub fn singular(self) -> &'static str {
        match self {
            Table => msg::table(),
            Columns => msg::column(),
            Keys => msg::key(),
            Foreign => msg::foreign_key(),
            Indexes => msg::index(),
            Checks => msg::constraint(),
            Grants => msg::grant(),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Table => "grid",
            Columns => "columns",
            Keys => "key",
            Foreign => "fk",
            Indexes => "index",
            Checks => "check",
            Grants => "shield",
        }
    }

    pub fn count(self, d: &Design) -> usize {
        match self {
            Table => 1,
            Columns => d.columns.len(),
            Keys => d.keys.len(),
            Foreign => d.foreign_keys.len(),
            Indexes => d.indexes.len(),
            Checks => d.checks.len(),
            Grants => d.grants.len(),
        }
    }

    pub fn append(self, d: &mut Design) -> Item {
        let index = self.count(d);
        match self {
            Table => return Item::default(),
            Columns => d.columns.push(Column {
                data_type: match d.dialect {
                    Dialect::Sqlite => "TEXT",
                    Dialect::Ms => "nvarchar(255)",
                    Dialect::Mysql | Dialect::Maria => "VARCHAR(255)",
                    _ => "text",
                }
                .into(),
                ..Default::default()
            }),
            Keys => d.keys.push(Key {
                primary: !d.keys.iter().any(|key| key.primary),
                ..Default::default()
            }),
            Foreign => d.foreign_keys.push(ForeignKey {
                ref_schema: d.schema.clone(),
                ..Default::default()
            }),
            Indexes => d.indexes.push(Index::default()),
            Checks => d.checks.push(Check::default()),
            Grants => d.grants.push(Grant {
                privileges: vec!["SELECT".into()],
                ..Default::default()
            }),
        }
        Item { group: self, index }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Item {
    pub group: Group,
    pub index: usize,
}

impl Item {
    pub fn title(self, d: &Design) -> String {
        let i = self.index;
        let name = match self.group {
            Table => {
                return if d.name.is_empty() {
                    msg::new_name().into()
                } else {
                    d.name.clone()
                };
            }
            Columns => &d.columns[i].name,
            Keys => {
                let k = &d.keys[i];
                if k.name.is_empty() {
                    return if k.primary {
                        "PRIMARY KEY".to_owned()
                    } else {
                        format!("UNIQUE ({})", k.columns.join(", "))
                    };
                }
                &k.name
            }
            Foreign => &d.foreign_keys[i].name,
            Indexes => &d.indexes[i].name,
            Checks => &d.checks[i].name,
            Grants => &d.grants[i].role,
        };
        if name.is_empty() {
            format!("{} {}", self.group.singular(), i + 1)
        } else {
            name.clone()
        }
    }

    pub fn shift(&mut self, d: &mut Design, by: isize) -> bool {
        let Some(next) = self
            .index
            .checked_add_signed(by)
            .filter(|i| *i < self.group.count(d))
        else {
            return false;
        };
        let old = self.index;
        match self.group {
            Table => return false,
            Columns => d.columns.swap(old, next),
            Keys => d.keys.swap(old, next),
            Foreign => d.foreign_keys.swap(old, next),
            Indexes => d.indexes.swap(old, next),
            Checks => d.checks.swap(old, next),
            Grants => d.grants.swap(old, next),
        }
        self.index = next;
        true
    }

    pub fn used(self, d: &Design) -> bool {
        if self.group != Columns {
            return false;
        }
        let name = &d.columns[self.index].name;
        d.keys.iter().any(|k| k.columns.contains(name))
            || d.foreign_keys.iter().any(|fk| {
                fk.columns.contains(name)
                    || (fk.ref_schema == d.schema
                        && fk.ref_table == d.name
                        && fk.ref_columns.contains(name))
            })
            || d.indexes
                .iter()
                .any(|i| i.columns.contains(name) || i.include.contains(name))
    }

    pub fn remove(&mut self, d: &mut Design) -> bool {
        if self.used(d) {
            return false;
        }
        let at = self.index;
        match self.group {
            Table => return false,
            Columns => {
                d.columns.remove(at);
            }
            Keys => {
                d.keys.remove(at);
            }
            Foreign => {
                d.foreign_keys.remove(at);
            }
            Indexes => {
                d.indexes.remove(at);
            }
            Checks => {
                d.checks.remove(at);
            }
            Grants => {
                d.grants.remove(at);
            }
        }
        if self.group.count(d) == 0 {
            *self = Self::default();
        } else {
            self.index = at.min(self.group.count(d) - 1);
        }
        true
    }
}

pub(super) fn type_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "character varying" => "varchar",
        "double precision" => "float8",
        "real" => "float4",
        "smallint" => "int2",
        "integer" => "int4",
        "bigint" => "int8",
        "boolean" => "bool",
        "numeric" => "decimal",
        "timestamp with time zone" => "timestamptz",
        "timestamp without time zone" => "timestamp",
        "time with time zone" => "timetz",
        "time without time zone" => "time",
        _ => return None,
    })
}

pub(super) fn short_type(name: &str) -> String {
    if let Some(suffix) = name.strip_prefix("character varying(") {
        format!("varchar({suffix}")
    } else if name.len() > 14
        && let Some(short) = type_alias(name)
    {
        short.to_owned()
    } else {
        name.to_owned()
    }
}

pub(super) fn quick_id(d: &mut Design) -> Option<Item> {
    if d.columns.iter().any(|c| c.name == "id")
        || d.keys.iter().any(|k| k.primary && !k.columns.is_empty())
    {
        return None;
    }
    if !d.dialect.supports_table_design() {
        return None;
    }
    let (data_type, identity) = match d.dialect {
        Dialect::Pg => ("bigint", "BY DEFAULT"),
        Dialect::Sqlite => ("INTEGER", ""),
        Dialect::Ms => ("BIGINT", "IDENTITY"),
        Dialect::Mysql | Dialect::Maria => ("BIGINT", "AUTO_INCREMENT"),
        _ => return None,
    };
    d.columns.insert(
        0,
        Column {
            name: "id".into(),
            data_type: data_type.into(),
            identity: identity.into(),
            not_null: true,
            ..Default::default()
        },
    );
    if let Some(key) = d.keys.iter_mut().find(|k| k.primary) {
        key.columns.push("id".into());
    } else {
        d.keys.insert(
            0,
            Key {
                primary: true,
                columns: vec!["id".into()],
                ..Default::default()
            },
        );
    }
    Some(Item {
        group: Columns,
        index: 0,
    })
}

/// References that are structured identifiers follow renames. Never rewrite a
/// user expression, whose literals and identifiers require different handling.
pub(super) fn rename_column(d: &mut Design, old: &str, new: &str) {
    let rename = |names: &mut Vec<String>| {
        for name in names.iter_mut().filter(|n| n.as_str() == old) {
            name.clear();
            name.push_str(new);
        }
    };
    for key in &mut d.keys {
        rename(&mut key.columns);
    }
    for fk in &mut d.foreign_keys {
        rename(&mut fk.columns);
        if fk.ref_schema == d.schema && fk.ref_table == d.name {
            rename(&mut fk.ref_columns);
        }
    }
    for index in &mut d.indexes {
        rename(&mut index.columns);
        rename(&mut index.include);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Members {
    Key,
    Local,
    Remote,
    Index,
    Include,
    Privileges,
}

impl Members {
    pub fn get(self, d: &Design, i: usize) -> &[String] {
        match self {
            Self::Key => &d.keys[i].columns,
            Self::Local => &d.foreign_keys[i].columns,
            Self::Remote => &d.foreign_keys[i].ref_columns,
            Self::Index => &d.indexes[i].columns,
            Self::Include => &d.indexes[i].include,
            Self::Privileges => &d.grants[i].privileges,
        }
    }

    pub fn toggle(self, d: &mut Design, i: usize, value: &str) {
        let values = match self {
            Self::Key => &mut d.keys[i].columns,
            Self::Local => &mut d.foreign_keys[i].columns,
            Self::Remote => &mut d.foreign_keys[i].ref_columns,
            Self::Index => &mut d.indexes[i].columns,
            Self::Include => &mut d.indexes[i].include,
            Self::Privileges => &mut d.grants[i].privileges,
        };
        if let Some(position) = values.iter().position(|v| v == value) {
            values.remove(position);
        } else {
            if self == Self::Privileges {
                if value == "ALL" {
                    values.clear()
                } else {
                    values.retain(|v| v != "ALL")
                }
            }
            values.push(value.to_owned());
        }
    }
}

/// A placeholder is for orientation only. A draft can never be copied as the
/// final statement or passed to the execution path.
#[derive(Default)]
pub(super) struct Preview {
    pub text: String,
    pub validation: Option<String>,
}
impl Preview {
    pub fn for_draft(d: &Design, columns: &[ColumnDraft]) -> Self {
        if let Some(i) = columns
            .iter()
            .zip(&d.columns)
            .position(|(state, col)| state.computed && col.generated.trim().is_empty())
        {
            return Self {
                text: format!("-- {}", msg::preview_error()),
                validation: Some(format!(
                    "{} {} · {}",
                    msg::column(),
                    i + 1,
                    msg::expression_required()
                )),
            };
        }
        Self::build(d)
    }

    pub fn build(d: &Design) -> Self {
        if d.columns.is_empty() {
            let name = if d.name.is_empty() {
                "table_name"
            } else {
                &d.name
            };
            let kind = if d.unlogged && d.dialect == Dialect::Pg {
                "UNLOGGED "
            } else {
                ""
            };
            let suffix = match d.dialect {
                Dialect::Sqlite => match (d.strict, d.without_rowid) {
                    (true, true) => " STRICT, WITHOUT ROWID",
                    (true, false) => " STRICT",
                    (false, true) => " WITHOUT ROWID",
                    _ => "",
                },
                Dialect::Mysql | Dialect::Maria => " ENGINE=InnoDB",
                _ => "",
            };
            return Self {
                text: format!(
                    "CREATE {kind}TABLE {}.{} (\n    -- {}\n){suffix};",
                    d.dialect.ident(&d.schema, true),
                    d.dialect.ident(name, true),
                    msg::preview_empty()
                ),
                validation: Some(
                    if d.name.is_empty() {
                        msg::preview_name()
                    } else {
                        msg::preview_empty()
                    }
                    .into(),
                ),
            };
        }
        if d.name.is_empty() {
            let mut placeholder = d.clone();
            placeholder.name = "table_name".into();
            return Self {
                text: placeholder.sql().unwrap_or_default(),
                validation: Some(msg::preview_name().into()),
            };
        }
        match d.sql() {
            Ok(text) => Self {
                text,
                validation: None,
            },
            Err(e) => Self {
                text: format!("-- {}", msg::preview_error()),
                validation: Some(format!("{e:#}")),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draft() -> Design {
        Design {
            schema: "workbench".into(),
            ..Default::default()
        }
    }

    #[test]
    fn empty_drafts_quote_identifiers_for_the_connection() {
        for (dialect, table, expected, suffix) in [
            (
                Dialect::Sqlite,
                "my\"table",
                "\"workbench\".\"my\"\"table\"",
                " STRICT, WITHOUT ROWID;",
            ),
            (
                Dialect::Pg,
                "my\"table",
                "\"workbench\".\"my\"\"table\"",
                ");",
            ),
            (Dialect::Ms, "my]table", "[workbench].[my]]table]", ");"),
            (
                Dialect::Mysql,
                "my`table",
                "`workbench`.`my``table`",
                " ENGINE=InnoDB;",
            ),
            (
                Dialect::Maria,
                "my`table",
                "`workbench`.`my``table`",
                " ENGINE=InnoDB;",
            ),
        ] {
            let d = Design {
                dialect,
                name: table.into(),
                strict: dialect == Dialect::Sqlite,
                without_rowid: dialect == Dialect::Sqlite,
                ..draft()
            };
            let preview = Preview::build(&d);
            assert!(preview.validation.is_some());
            assert!(preview.text.contains(expected), "{}", preview.text);
            assert!(preview.text.ends_with(suffix), "{}", preview.text);
        }
    }

    #[test]
    fn shortcut_builds_a_usable_id_and_a_native_default_column() {
        for (dialect, ty, identity, default_type) in [
            (Dialect::Pg, "bigint", "BY DEFAULT", "text"),
            (Dialect::Sqlite, "INTEGER", "", "TEXT"),
            (Dialect::Ms, "BIGINT", "IDENTITY", "nvarchar(255)"),
            (Dialect::Mysql, "BIGINT", "AUTO_INCREMENT", "VARCHAR(255)"),
            (Dialect::Maria, "BIGINT", "AUTO_INCREMENT", "VARCHAR(255)"),
        ] {
            let mut d = Design { dialect, ..draft() };
            quick_id(&mut d).unwrap();
            assert!(d.columns[0].not_null);
            assert_eq!(d.columns[0].data_type, ty);
            assert_eq!(d.columns[0].identity, identity);
            assert!(d.keys[0].primary);
            assert_eq!(d.keys[0].columns, ["id"]);
            Columns.append(&mut d);
            assert_eq!(d.columns[1].data_type, default_type);
            assert_eq!(groups(dialect).any(|g| g == Grants), dialect == Dialect::Pg);
        }
    }

    #[test]
    fn sqlite_autoincrement_requires_a_single_integer_primary_key() {
        let mut d = Design {
            dialect: Dialect::Sqlite,
            ..draft()
        };
        quick_id(&mut d).unwrap();
        assert!(auto_increment_allowed(&d, 0));
        d.without_rowid = true;
        assert!(!auto_increment_allowed(&d, 0));
        d.without_rowid = false;
        d.columns[0].data_type = "INT".into();
        assert!(!auto_increment_allowed(&d, 0));
        d.columns[0].data_type = "integer".into();
        d.keys[0].columns.push("other".into());
        assert!(!auto_increment_allowed(&d, 0));
        d.keys[0].columns.pop();
        assert!(auto_increment_allowed(&d, 0));
        d.keys[0].primary = false;
        assert!(!auto_increment_allowed(&d, 0));
    }

    #[test]
    fn computed_columns_keep_disabled_properties_out_of_the_sql_model() {
        for dialect in [Dialect::Ms, Dialect::Sqlite, Dialect::Mysql, Dialect::Maria] {
            let mut d = Design {
                dialect,
                name: "items".into(),
                ..draft()
            };
            Columns.append(&mut d);
            d.columns[0].name = "total".into();
            d.columns[0].not_null = true;
            d.columns[0].default = "0".into();
            let ty = d.columns[0].data_type.clone();
            let mut state = ColumnDraft::default();
            state.set_computed(&mut d, 0, true);
            assert_eq!(state.accepts_primary(dialect), dialect == Dialect::Ms);
            assert!(d.columns[0].default.is_empty());
            assert_eq!(d.columns[0].data_type.is_empty(), dialect == Dialect::Ms);
            assert_eq!(
                d.columns[0].not_null,
                !matches!(dialect, Dialect::Ms | Dialect::Maria)
            );
            let preview = Preview::for_draft(&d, std::slice::from_ref(&state));
            assert!(
                preview
                    .validation
                    .unwrap()
                    .contains(msg::expression_required())
            );
            d.columns[0].generated = "quantity * price".into();
            state.set_computed(&mut d, 0, false);
            assert!(state.accepts_primary(dialect));
            assert!(d.columns[0].generated.is_empty());
            assert_eq!(d.columns[0].default, "0");
            assert_eq!(d.columns[0].data_type, ty);
            assert!(d.columns[0].not_null);
            state.set_computed(&mut d, 0, true);
            assert_eq!(d.columns[0].generated, "quantity * price");
        }
    }

    #[test]
    fn referential_actions_are_dialect_specific() {
        for dialect in [
            Dialect::Pg,
            Dialect::Sqlite,
            Dialect::Ms,
            Dialect::Mysql,
            Dialect::Maria,
        ] {
            let choices = actions(dialect);
            assert_eq!(choices.contains(&"RESTRICT"), dialect != Dialect::Ms);
            assert_eq!(choices.contains(&"SET DEFAULT"), !dialect.mysql());
            assert!(choices.contains(&"SET NULL"));
            assert!(choices.contains(&"CASCADE"));
            assert!(choices.contains(&"NO ACTION"));
        }
    }

    #[test]
    fn placeholders_cannot_be_submitted_or_copied_as_valid_ddl() {
        let mut d = draft();
        let initial = Preview::build(&d);
        assert!(initial.validation.is_some());
        assert!(initial.text.contains("table_name"));
        quick_id(&mut d).unwrap();
        assert!(quick_id(&mut d).is_none());
        assert!(Preview::build(&d).validation.is_some());
        d.name = "table_name".into();
        let ok = Preview::build(&d);
        assert!(ok.validation.is_none());
        assert_eq!(ok.text, d.sql().unwrap());
        assert!(ok.text.contains("GENERATED BY DEFAULT AS IDENTITY"));
        assert!(ok.text.contains("PRIMARY KEY"));
        d.columns[0].default = "3".into();
        let invalid = Preview::build(&d);
        assert!(invalid.validation.is_some());
        assert!(!invalid.text.contains("CREATE"));
    }

    #[test]
    fn aliases_are_only_presentation_for_builtin_types() {
        assert_eq!(type_alias("character varying"), Some("varchar"));
        assert_eq!(short_type("character varying(100)"), "varchar(100)");
        assert_eq!(short_type("timestamp with time zone"), "timestamptz");
        assert_eq!(
            short_type("workbench.character_varying"),
            "workbench.character_varying"
        );
        assert_eq!(type_alias("\"char\""), None);
    }

    #[test]
    fn quick_id_uses_an_existing_empty_primary_key() {
        let mut d = draft();
        d.name = "articles".into();
        Keys.append(&mut d);
        d.keys[0].name = "pk_articles".into();
        quick_id(&mut d).unwrap();
        assert_eq!(d.keys.len(), 1);
        assert!(
            d.sql()
                .unwrap()
                .contains("CONSTRAINT \"pk_articles\" PRIMARY KEY (\"id\")")
        );
    }

    #[test]
    fn deleting_and_moving_items_keeps_a_valid_selection() {
        let mut d = draft();
        for group in GROUPS {
            let mut first = group.append(&mut d);
            assert_eq!(first.index, 0);
            let mut second = group.append(&mut d);
            assert_eq!(second.index, 1);
            assert!(!first.shift(&mut d, -1));
            assert!(!second.shift(&mut d, 1));
            assert!(second.shift(&mut d, -1));
            assert_eq!(second.index, 0);
            assert!(second.remove(&mut d));
            assert_eq!(second.index, 0);
            assert!(second.remove(&mut d));
            assert_eq!(second, Item::default());
            assert!(!second.remove(&mut d));
        }
    }

    #[test]
    fn column_renames_follow_structured_references_only() {
        let mut d = draft();
        d.name = "places".into();
        let mut key = quick_id(&mut d).unwrap();
        Columns.append(&mut d);
        d.columns[1].name = "parent_id".into();
        for table in ["places", "branches"] {
            let i = Foreign.append(&mut d).index;
            d.foreign_keys[i].ref_table = table.into();
            Members::Local.toggle(&mut d, i, "parent_id");
            Members::Remote.toggle(&mut d, i, "id");
        }
        let i = Indexes.append(&mut d).index;
        Members::Index.toggle(&mut d, i, "parent_id");
        Members::Include.toggle(&mut d, i, "id");
        d.indexes[i].predicate = "id > 0".into();
        assert!(key.used(&d));
        assert!(!key.remove(&mut d));
        rename_column(&mut d, "id", "plus");
        d.columns[0].name = "plus".into();
        assert_eq!(d.keys[0].columns, ["plus"]);
        assert_eq!(d.foreign_keys[0].ref_columns, ["plus"]);
        assert_eq!(d.foreign_keys[1].ref_columns, ["id"]);
        assert_eq!(d.indexes[0].include, ["plus"]);
        assert_eq!(d.indexes[0].predicate, "id > 0");
        assert!(key.shift(&mut d, 1));
        assert!(key.used(&d));
    }

    #[test]
    fn multi_column_order_and_privileges_follow_explicit_clicks() {
        let mut d = draft();
        Keys.append(&mut d);
        for name in ["b", "a", "b", "b"] {
            Members::Key.toggle(&mut d, 0, name);
        }
        assert_eq!(Members::Key.get(&d, 0), ["a", "b"]);
        Grants.append(&mut d);
        Members::Privileges.toggle(&mut d, 0, "UPDATE");
        assert_eq!(d.grants[0].privileges, ["SELECT", "UPDATE"]);
        Members::Privileges.toggle(&mut d, 0, "ALL");
        assert_eq!(d.grants[0].privileges, ["ALL"]);
        Members::Privileges.toggle(&mut d, 0, "SELECT");
        assert_eq!(d.grants[0].privileges, ["SELECT"]);
    }
}
