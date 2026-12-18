//! Value constraints are derived from the column definition, never from the
//! currently visible page. An empty enum list deliberately fails closed.
use super::{Cell, Field, Kind, Result, ensure, tr};
use std::sync::Arc;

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

    pub(super) fn check_value(&self, value: &Cell) -> Result<()> {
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
