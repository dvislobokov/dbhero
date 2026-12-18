//! JSON edits keep the original spelling of values. Round-tripping through a
//! map would discard duplicate keys, reorder objects and rewrite numbers.
use crate::{editor::Dialect, i18n as tr};
use std::{borrow::Cow, ops::Range};

#[derive(Debug)]
pub struct SyntaxError {
    pub message: String,
    pub offset: usize,
}

pub fn validate(source: &str) -> Result<(), String> {
    check_syntax(source).map_err(|error| error.message)
}

fn check_syntax(source: &str) -> Result<(), SyntaxError> {
    serde_json::from_str::<serde::de::IgnoredAny>(source)
        .map(|_| ())
        .map_err(|error| {
            // serde reports byte columns. GPUI navigates via byte offsets,
            // but the displayed column must count characters, including Unicode.
            let offset = if error.is_eof() {
                source.len()
            } else {
                let start: usize = source
                    .split_inclusive('\n')
                    .take(error.line().saturating_sub(1))
                    .map(str::len)
                    .sum();
                source.floor_char_boundary(
                    (start + error.column().saturating_sub(1)).min(source.len()),
                )
            };
            let prefix = &source[..offset];
            let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
            let col = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
            SyntaxError {
                message: tr::json_error(line, col),
                offset,
            }
        })
}

// Only scan validated input. Strings and scalar tokens are copied verbatim.
fn tokens(source: &str) -> impl Iterator<Item = (u8, Range<usize>)> + '_ {
    let bytes = source.as_bytes();
    let mut end = 0;
    std::iter::from_fn(move || {
        while bytes.get(end)?.is_ascii_whitespace() {
            end += 1;
        }
        let start = end;
        let token = bytes[start];
        end += 1;
        match token {
            b'"' => {
                while let Some(&c) = bytes.get(end) {
                    end += 1;
                    match c {
                        b'\\' => end += 1,
                        b'"' => break,
                        _ => {}
                    }
                }
            }
            b'[' | b'{' | b']' | b'}' | b',' | b':' => (),
            _ => {
                while bytes
                    .get(end)
                    .is_some_and(|c| !c.is_ascii_whitespace() && !b",]}".contains(c))
                {
                    end += 1;
                }
            }
        }
        Some((token, start..end))
    })
}

pub fn format(source: &str, pretty: bool) -> Result<String, String> {
    validate(source)?;
    const PRETTY_LIMIT: usize = 16 * 1024 * 1024;
    let mut out = String::with_capacity(source.len().min(PRETTY_LIMIT));
    let mut indent = 0_usize;
    let mut previous = None;
    for (token, span) in tokens(source) {
        let closes = matches!(token, b'}' | b']');
        if closes {
            indent -= 1;
        }
        let opens = matches!(previous, Some(b'[' | b'{'));
        if pretty && ((opens != closes) || previous == Some(b',')) {
            // Pathological nesting should never allocate gigabytes of whitespace.
            if out.len().saturating_add(indent * 2 + 1) > PRETTY_LIMIT {
                return Err(tr::json_format_large().to_owned());
            }
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', indent * 2));
        } else if pretty && previous == Some(b':') {
            out.push(' ');
        }
        if pretty && out.len().saturating_add(span.len()) > PRETTY_LIMIT {
            return Err(tr::json_format_large().to_owned());
        }
        out.push_str(&source[span]);
        if matches!(token, b'{' | b'[') {
            indent += 1;
        }
        previous = Some(token);
    }
    Ok(out)
}

#[derive(Clone, Debug)]
pub enum Key {
    Root,
    Field(String),
    Index(usize),
}

#[derive(Debug)]
pub struct Node {
    pub key: Key,
    pub token: u8,
    pub span: Range<usize>,
    pub parent: Option<usize>,
    pub depth: usize,
    pub children: usize,
    // Exclusive upper bound of all descendants in document order.
    pub end: usize,
}

impl Node {
    pub fn label(&self) -> Cow<'_, str> {
        match &self.key {
            Key::Root => "$".into(),
            Key::Field(key) if key.is_empty() => "\"\"".into(),
            Key::Field(key) => key.as_str().into(),
            Key::Index(i) => format!("[{i}]").into(),
        }
    }

    pub fn summary<'a>(&self, source: &'a str) -> Cow<'a, str> {
        match self.token {
            b'{' => format!("{{{}}}", self.children).into(),
            b'[' => format!("[{}]", self.children).into(),
            _ => source[self.span.clone()].into(),
        }
    }

    fn matches(&self, source: &str, needle: &str) -> bool {
        if self.label().to_lowercase().contains(needle) {
            return true;
        }
        if matches!(self.token, b'{' | b'[') {
            return false;
        }
        let value = &source[self.span.clone()];
        value.to_lowercase().contains(needle)
            || (self.token == b'"'
                && value.contains('\\')
                && serde_json::from_str::<String>(value)
                    .is_ok_and(|s| s.to_lowercase().contains(needle)))
    }
}

#[derive(Debug)]
pub struct Tree {
    pub nodes: Vec<Node>,
}

impl Tree {
    // Limit the index only. Values remain available in the text editor.
    pub fn parse(source: &str) -> Result<Option<Self>, SyntaxError> {
        check_syntax(source)?;
        let mut nodes: Vec<Node> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        let mut field = None;
        let mut items = tokens(source).peekable();
        while let Some((token, span)) = items.next() {
            match token {
                b':' | b',' => continue,
                b']' | b'}' => {
                    let Some(index) = stack.pop() else {
                        return Ok(None);
                    };
                    nodes[index].span.end = span.end;
                    nodes[index].end = nodes.len();
                    continue;
                }
                b'"' if items.peek().is_some_and(|(next, _)| *next == b':') => {
                    let Ok(key) = serde_json::from_str::<String>(&source[span]) else {
                        return Ok(None);
                    };
                    field = Some(Key::Field(key));
                    continue;
                }
                _ => {}
            }
            let id = nodes.len();
            if id == 50_000 {
                return Ok(None);
            }
            let parent = stack.last().copied();
            let key = if let Some(i) = parent {
                let key = field.take().unwrap_or(Key::Index(nodes[i].children));
                nodes[i].children += 1;
                key
            } else {
                Key::Root
            };
            nodes.push(Node {
                key,
                token,
                span,
                parent,
                depth: stack.len(),
                children: 0,
                end: id + 1,
            });
            if matches!(token, b'{' | b'[') {
                stack.push(id);
            }
        }
        Ok(Some(Self { nodes }))
    }

    pub fn visible(
        &self,
        source: &str,
        open: &std::collections::HashSet<usize>,
        query: &str,
    ) -> Vec<usize> {
        if query.is_empty() {
            let mut ids = Vec::new();
            let mut i = 0;
            while i < self.nodes.len() {
                ids.push(i);
                i = if open.contains(&i) {
                    i + 1
                } else {
                    self.nodes[i].end
                };
            }
            return ids;
        }
        let needle = query.to_lowercase();
        let mut found = vec![false; self.nodes.len()];
        for (i, node) in self.nodes.iter().enumerate().rev() {
            found[i] |= node.matches(source, &needle);
            if found[i]
                && let Some(parent) = node.parent
            {
                found[parent] = true;
            }
        }
        found
            .into_iter()
            .enumerate()
            .filter_map(|(i, show)| show.then_some(i))
            .collect()
    }

    fn keys(&self, mut i: usize) -> Vec<&Key> {
        let mut keys = Vec::new();
        while let Some(parent) = self.nodes[i].parent {
            keys.push(&self.nodes[i].key);
            i = parent;
        }
        keys.reverse();
        keys
    }

    pub fn path(&self, id: usize) -> String {
        let mut path = String::from("$");
        for key in self.keys(id) {
            match key {
                Key::Index(n) => path.push_str(&format!("[{n}]")),
                Key::Field(s) => {
                    path.push('.');
                    if s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        path.push_str(s);
                    } else {
                        path.push_str(&serde_json::to_string(s).expect("string serialization"));
                    }
                }
                Key::Root => (),
            }
        }
        path
    }

    pub fn can_sql(&self, id: usize, column: &str, dialect: Dialect) -> bool {
        !matches!(
            dialect,
            Dialect::Cassandra | Dialect::Mongo | Dialect::Redis
        ) && !column.is_empty()
            && !column.contains('\0')
            && (!matches!(dialect, Dialect::Pg | Dialect::ClickHouse)
                || !self
                    .keys(id)
                    .iter()
                    .any(|key| matches!(key,Key::Field(v) if v.contains('\0'))))
    }

    pub fn sql(&self, id: usize, column: &str, dialect: Dialect) -> Option<String> {
        if !self.can_sql(id, column, dialect) {
            return None;
        }
        let col = dialect.ident(column, true);
        if id == 0 {
            return Some(col);
        }
        let nested = matches!(self.nodes[id].token, b'{' | b'[');
        if dialect == Dialect::ClickHouse {
            // JSONExtractRaw accepts literal keys and one-based array positions.
            let args = self
                .keys(id)
                .iter()
                .filter_map(|key| match key {
                    Key::Field(value) => Some(dialect.text_literal(value)),
                    Key::Index(index) => Some((index + 1).to_string()),
                    Key::Root => None,
                })
                .collect::<Vec<_>>()
                .join(", ");
            return Some(format!("JSONExtractRaw(toString({col}), {args})"));
        }
        if dialect == Dialect::Pg {
            let mut keys = vec![];
            for key in self.keys(id) {
                let text = match key {
                    Key::Field(value) => value.clone(),
                    Key::Index(index) => index.to_string(),
                    Key::Root => continue,
                };
                keys.push(dialect.text_literal(&text));
            }
            let op = if nested { "#>" } else { "#>>" };
            return Some(format!("({col}::json {op} ARRAY[{}])", keys.join(", ")));
        }
        let path = self.path(id);
        let literal = if dialect.mysql() && !path.contains(['\\', '\'']) {
            format!("'{path}'")
        } else {
            dialect.text_literal(&path)
        };
        let function = match dialect {
            Dialect::Ms if nested => "JSON_QUERY",
            Dialect::Ms => "JSON_VALUE",
            Dialect::Mysql | Dialect::Maria | Dialect::Sqlite => "JSON_EXTRACT",
            _ => return None,
        };
        Some(format!("{function}({col}, {literal})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn error_points_to_a_character_boundary_and_search_decodes_string_escapes() {
        let invalid = "{\n  \"🎈я\": ]}";
        let error = Tree::parse(invalid).unwrap_err();
        assert_eq!(&invalid[error.offset..], "]}");
        assert_eq!(error.message, tr::json_error(2, 9));
        let open = "{\n  \"x\":";
        assert_eq!(Tree::parse(open).unwrap_err().offset, open.len());
        let json = r#"{"data":[{"name":"\u041C\u0438\u0440"}]}"#;
        let tree = Tree::parse(json).unwrap().unwrap();
        assert_eq!(tree.visible(json, &Default::default(), "мир"), [0, 1, 2, 3]);
    }

    #[test]
    fn large_documents_keep_complete_text_without_an_unbounded_tree() {
        let many = format!("[{}0]", "1,".repeat(50_000));
        assert!(Tree::parse(&many).unwrap().is_none());
        assert_eq!(format(&many, false).unwrap(), many);
        assert!(Tree::parse(&format!("{}x]", &many[..many.len() - 1])).is_err());
        let deep = format!("{}0{}", "[".repeat(3_000), "]".repeat(3_000));
        assert!(format(&deep, true).is_err());
    }

    #[test]
    fn formatting_preserves_order_duplicates_numbers_and_escapes() {
        let value = r#"{"z": 123456789012345678901234567890.000, "a":[], "z":-1.20e-6, "b":[{},{"q":"text , [ : \" \\ \u0031"}]}"#;
        let pretty = format(value, true).unwrap();
        assert!(pretty.contains("\n  \"a\": [],\n"));
        assert!(pretty.contains(r#""z": -1.20e-6"#));
        assert_eq!(
            format(&pretty, false).unwrap(),
            format(value, false).unwrap()
        );
        assert_eq!(format(&pretty, true).unwrap(), pretty);
        assert_eq!(
            format(r#" [  "a b" ,true, null, {}, [ ] ] "#, false).unwrap(),
            r#"["a b",true,null,{},[]]"#
        );
        for bad in [
            "",
            "  ",
            "[1,]",
            "false false",
            r#"{"x": }"#,
            "01",
            "NaN",
            "[",
            r#""a\x""#,
        ] {
            assert!(validate(bad).is_err(), "{bad}");
            assert!(Tree::parse(bad).is_err(), "{bad}");
        }
        assert!(validate("{\n  \"x\": }").unwrap_err().contains('2'));
    }

    #[test]
    fn tree_retains_exact_offsets_and_generates_dialect_expressions() {
        let original = r#" {"items":[{"x.y":"Снег","x.y":"Лёд"}],"it's":[null]} "#;
        let tree = Tree::parse(original).unwrap().unwrap();
        assert_eq!(
            &original[tree.nodes[2].span.clone()],
            r#"{"x.y":"Снег","x.y":"Лёд"}"#
        );
        assert_eq!(&original[tree.nodes[4].span.clone()], r#""Лёд""#);
        assert_eq!(tree.path(3), r#"$.items[0]."x.y""#);
        assert_eq!(
            tree.sql(3, "payload", Dialect::ClickHouse).unwrap(),
            "JSONExtractRaw(toString(`payload`), 'items', 1, 'x.y')"
        );
        assert_eq!(tree.visible(original, &[0].into(), ""), [0, 1, 5]);
        assert_eq!(
            tree.visible(original, &Default::default(), "лЁд"),
            [0, 1, 2, 4]
        );
        assert!(
            tree.sql(6, "payload", Dialect::Pg)
                .unwrap()
                .contains("E'it''s'")
        );
        assert!(
            tree.sql(1, "payload", Dialect::Ms)
                .unwrap()
                .starts_with("JSON_QUERY(")
        );
        assert!(
            tree.sql(3, "payload", Dialect::Ms)
                .unwrap()
                .starts_with("JSON_VALUE(")
        );
        for dialect in [Dialect::Mysql, Dialect::Maria] {
            assert!(tree.sql(6, "data", dialect).unwrap().contains("CONVERT(X'"));
        }
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let expr = tree.sql(3, "a\"b", Dialect::Sqlite).unwrap();
        let sql = format!("SELECT {expr} FROM (SELECT ? AS \"a\"\"b\")");
        let found: String = db.query_row(&sql, [original], |row| row.get(0)).unwrap();
        assert_eq!(found, "Снег");
    }
}
