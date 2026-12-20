//! Table metadata shared by the editor, generators and model exporters.
use anyhow::{Context, Result, ensure};
use dbhero_core::{Dialect, i18n as tr};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Null,
    Number,
    Bool,
    Text,
    Binary,
    /// A complete MongoDB document as Extended JSON.
    Document,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cell {
    pub text: String,
    pub kind: Kind,
}
impl Cell {
    // PostgreSQL uses t/f, JSON and native CQL use true/false.
    // Unexpected representations must stay intact in a file export.
    pub fn boolean(&self) -> Option<bool> {
        match (self.kind, self.text.as_str()) {
            (Kind::Bool, "t" | "1" | "true") => Some(true),
            (Kind::Bool, "f" | "0" | "false") => Some(false),
            _ => None,
        }
    }

    pub fn binary(bytes: &[u8]) -> Self {
        use std::fmt::Write;
        let mut hex = String::with_capacity(2 + bytes.len() * 2);
        hex.push_str("0x");
        for byte in bytes {
            let _ = write!(hex, "{byte:02x}");
        }
        Self::new(hex, Kind::Binary)
    }
    pub fn null() -> Self {
        Self::new("NULL", Kind::Null)
    }
    pub fn new(text: impl Into<String>, kind: Kind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}
impl std::ops::Deref for Cell {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}
impl PartialEq<&str> for Cell {
    fn eq(&self, rhs: &&str) -> bool {
        self.text == *rhs
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Editor {
    #[default]
    Plain,
    Json(JsonRoot),
    Enum(Arc<[String]>),
}

/// ISJSON may restrict what is allowed at the top level, even when the
/// document itself is well formed. SQL NULL is handled separately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JsonRoot {
    #[default]
    Any,
    ObjectOrArray,
    Object,
    Array,
    Scalar,
}

impl JsonRoot {
    pub fn check(self, source: &str) -> Result<(), &'static str> {
        let value = source.trim_start();
        match self {
            Self::ObjectOrArray if !value.starts_with(['{', '[']) => {
                Err(tr::json_container_required())
            }
            Self::Object if !value.starts_with('{') => Err(tr::json_object_required()),
            Self::Array if !value.starts_with('[') => Err(tr::json_array_required()),
            Self::Scalar
                if !value.starts_with(['"', '-'])
                    && !value.starts_with(|c: char| c.is_ascii_digit()) =>
            {
                Err(tr::json_scalar_required())
            }
            _ => Ok(()),
        }
    }
}

impl Editor {
    pub fn json_root(&self) -> Option<JsonRoot> {
        match self {
            Self::Json(root) => Some(*root),
            _ => None,
        }
    }

    pub fn declared(ty: &str) -> Self {
        if ty.trim().eq_ignore_ascii_case("json") {
            Self::Json(JsonRoot::Any)
        } else {
            Self::Plain
        }
    }

    pub fn mysql(ty: &str) -> Self {
        if ty.eq_ignore_ascii_case("enum")
            || ty.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("enum("))
        {
            Self::Enum(labels(ty).unwrap_or_default().into())
        } else {
            Self::declared(ty)
        }
    }

    // Match a complete single-column predicate only. An OR condition, a
    // computed expression or a negative check does not imply a JSON column.
    pub fn mark_checked_json(fields: &mut [Field], check: &str, ms: bool) {
        let head = check.trim_start_matches(|c: char| c == '(' || c.is_whitespace());
        let Some((function, arg)) = head.split_once('(') else {
            return;
        };
        let expected = if ms { "isjson" } else { "json_valid" };
        if !function.trim().eq_ignore_ascii_case(expected) {
            return;
        }
        let arg = arg.trim_start();
        for field in fields {
            if field.editor != Self::Plain {
                continue;
            }
            let quoted = if ms {
                format!("[{}]", field.name.replace(']', "]]"))
            } else {
                format!("`{}`", field.name.replace('`', "``"))
            };
            let Some(tail) = arg
                .strip_prefix(&quoted)
                .or_else(|| arg.strip_prefix(&field.name))
            else {
                continue;
            };
            let Some((kind, tail)) = tail.split_once(')') else {
                continue;
            };
            let root = match (ms, kind.trim()) {
                (false, "") => JsonRoot::Any,
                (true, "") => JsonRoot::ObjectOrArray,
                (true, other) if other.starts_with(',') => {
                    match other[1..].trim().to_ascii_uppercase().as_str() {
                        "VALUE" => JsonRoot::Any,
                        "OBJECT" => JsonRoot::Object,
                        "ARRAY" => JsonRoot::Array,
                        "SCALAR" => JsonRoot::Scalar,
                        _ => continue,
                    }
                }
                _ => continue,
            };
            let end = tail
                .trim()
                .trim_end_matches(|c: char| c == ')' || c.is_whitespace());
            if (!ms && end.is_empty())
                || end.strip_prefix('=').is_some_and(|s| {
                    s.trim_start_matches(|c: char| c == '(' || c.is_whitespace()) == "1"
                })
            {
                field.editor = Self::Json(root);
                return;
            }
        }
    }

    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Enum(labels) => {
                std::mem::size_of_val(labels.as_ref())
                    + labels.iter().map(String::capacity).sum::<usize>()
            }
            _ => 0,
        }
    }
}

impl Field {
    /// Also offer the editor explicitly for nullable text and legacy JSON
    /// stored as text. Only declared JSON requires JSON in the row form.
    pub fn can_open_json(&self) -> bool {
        match self.editor {
            Editor::Enum(_) => false,
            Editor::Json(_) => true,
            Editor::Plain => matches!(
                self.ty
                    .split(['(', ' '])
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str(),
                "char"
                    | "nchar"
                    | "varchar"
                    | "nvarchar"
                    | "character"
                    | "text"
                    | "ntext"
                    | "tinytext"
                    | "mediumtext"
                    | "longtext"
                    | "clob"
                    | "citext"
            ),
        }
    }

    pub fn check_value(&self, value: &Cell) -> Result<()> {
        if value.kind == Kind::Null {
            return Ok(());
        }
        ensure!(!value.text.contains('\0'), tr::bad_value(&self.name));
        match &self.editor {
            Editor::Plain => (),
            Editor::Enum(options) => {
                ensure!(!options.is_empty(), tr::edit_enum_missing());
                ensure!(
                    value.kind == Kind::Text && options.iter().any(|label| label == &value.text),
                    tr::edit_enum_value(&self.name)
                );
            }
            Editor::Json(root) => {
                ensure!(value.kind == Kind::Text, tr::bad_value(&self.name));
                if let Err(error) = crate::json::validate(&value.text) {
                    anyhow::bail!(tr::edit_json_error(&self.name, error));
                }
                if let Err(error) = root.check(&value.text) {
                    anyhow::bail!(tr::edit_json_error(&self.name, error));
                }
            }
        }
        Ok(())
    }
}

// Read the quoted labels from information_schema.COLUMNS.COLUMN_TYPE.
// This is metadata, not a comma-separated list or a SQL statement to run.
fn labels(ty: &str) -> Option<Vec<String>> {
    let mut chars = ty.get(5..)?.strip_suffix(')')?.chars().peekable();
    let mut out = Vec::new();
    loop {
        if chars.next()? != '\'' {
            return None;
        }
        let mut label = String::new();
        loop {
            match chars.next()? {
                '\'' if chars.next_if_eq(&'\'').is_some() => label.push('\''),
                '\'' => break,
                // COLUMN_TYPE uses doubled quotes, but escapes backslashes
                // and line breaks even in NO_BACKSLASH_ESCAPES sessions.
                '\\' => label.push(match chars.next()? {
                    '\\' => '\\',
                    'n' => '\n',
                    'r' => '\r',
                    '0' => '\0',
                    _ => return None,
                }),
                c => label.push(c),
            }
        }
        out.push(label);
        match chars.next() {
            None => return Some(out),
            Some(',') => (),
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_text_uses_only_unambiguous_json_constraints() {
        let identify = |name: &str, check: &str, ms| {
            let mut field = Field {
                name: name.to_owned(),
                ty: "text".to_string(),
                editor: Editor::Plain,
                nullable: true,
                generated: false,
                defaulted: false,
            };
            Editor::mark_checked_json(std::slice::from_mut(&mut field), check, ms);
            field.editor.json_root()
        };
        assert_eq!(
            identify("x", "(isjson([x])=(1))", true),
            Some(JsonRoot::ObjectOrArray)
        );
        assert_eq!(
            identify("x]", "( ISJSON([x]]], Array) = 1 )", true),
            Some(JsonRoot::Array)
        );
        assert_eq!(
            identify("x", "ISJSON(x,VALUE)=1", true),
            Some(JsonRoot::Any)
        );
        assert_eq!(
            identify("o", "ISJSON([o],OBJECT)=(1)", true),
            Some(JsonRoot::Object)
        );
        assert_eq!(identify("x", "json_valid(`x`)", false), Some(JsonRoot::Any));
        for expr in [
            "(isjson([x])=(0))",
            "ISJSON(x)=1 OR [b]=2",
            "ISJSON(x2)=1",
            "ISJSON(trim(x))=1",
            "ISJSON([x], mystery)=1",
            "NOT isjson([x])=1",
            "x IS NOT NULL",
        ] {
            assert_eq!(identify("x", expr, true), None, "{expr}");
        }
        assert_eq!(identify("x", "json_valid(`x`) = 0", false), None);
        for source in ["[]", "  {}"] {
            assert!(JsonRoot::ObjectOrArray.check(source).is_ok());
            assert!(JsonRoot::Scalar.check(source).is_err());
        }
        for source in ["null", "true", "123", "\"item\""] {
            assert!(JsonRoot::ObjectOrArray.check(source).is_err());
            assert!(JsonRoot::Any.check(source).is_ok());
        }
        assert!(JsonRoot::Scalar.check("false").is_err());
        assert!(JsonRoot::Scalar.check("-123").is_ok());
    }

    #[test]
    fn enum_labels_are_not_split_on_embedded_commas_and_quotes() {
        let Editor::Enum(list) = Editor::mysql(r"enum('draft','a,b','it''s','Привет','','NULL')")
        else {
            panic!()
        };
        assert_eq!(&*list, ["draft", "a,b", "it's", "Привет", "", "NULL"]);
        let escaped =
            labels(r"enum('C:\\path','a\\''quote','line\nend','\\n','\\','a\rb')").unwrap();
        assert_eq!(
            escaped,
            [r"C:\path", "a\\'quote", "line\nend", r"\n", "\\", "a\rb"]
        );
        for invalid in [
            "enum",
            "enum(",
            "enum()",
            "enum('x',)",
            "enum('bad')x",
            "enum(unquoted)",
        ] {
            assert!(matches!(Editor::mysql(invalid), Editor::Enum(v) if v.is_empty()));
        }
        assert_eq!(Editor::mysql("set('x','y')"), Editor::Plain);
    }
}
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

#[derive(Debug, Default)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub ddl: String,
    pub view: bool,
    pub relation: &'static str,
    pub loaded: bool,
    pub groups: Vec<Group>,
    pub primary: Vec<String>,
    pub fields: Vec<Field>,
    pub transactional: bool,
    pub links: Vec<Link>,
    pub comment: String,
}
#[derive(Debug, Clone, Default)]
pub struct Link {
    pub name: String,
    pub schema: String,
    pub table: String,
    pub columns: Vec<(String, String)>,
    pub incoming: bool,
}
#[derive(Debug)]
pub struct Group {
    pub title: &'static str,
    pub items: Vec<(String, String)>,
}
pub const COL: &str = "Columns";
pub const KEY: &str = "Keys";
pub const IDX: &str = "Indexes";
pub const FK: &str = "Foreign keys";
pub const REFS: &str = "Incoming references";
pub const CHECK: &str = "Constraints";
pub const TRIGGER: &str = "Triggers";
impl Table {
    pub fn link(
        &mut self,
        name: &str,
        incoming: bool,
        schema: &str,
        table: &str,
        local: &str,
        remote: &str,
    ) {
        let pair = (local.to_owned(), remote.to_owned());
        if let Some(link) = self.links.iter_mut().find(|l| {
            l.name == name && l.incoming == incoming && l.schema == schema && l.table == table
        }) {
            link.columns.push(pair);
        } else {
            self.links.push(Link {
                name: name.into(),
                incoming,
                schema: schema.into(),
                table: table.into(),
                columns: vec![pair],
            });
        }
    }
    pub fn link_groups(&mut self) {
        for i in 0..self.links.len() {
            let l = &self.links[i];
            let local = l
                .columns
                .iter()
                .map(|v| v.0.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let remote = l
                .columns
                .iter()
                .map(|v| v.1.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let detail = format!("({local}) → {}.{} ({remote})", l.schema, l.table);
            self.add(if l.incoming { REFS } else { FK }, l.name.clone(), detail);
        }
    }
    pub fn add(&mut self, title: &'static str, name: String, detail: String) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.title == title) {
            g.items.push((name, detail))
        } else {
            self.groups.push(Group {
                title,
                items: vec![(name, detail)],
            })
        }
    }
    pub fn sql(&self) -> String {
        format!(
            "SELECT * FROM {}.{};",
            dbhero_core::quote(&self.schema),
            dbhero_core::quote(&self.name)
        )
    }
}
