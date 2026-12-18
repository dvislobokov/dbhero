//! Byte offsets for the current editor snapshot. Database offsets and GPUI's
//! UTF-16 selection are converted at the boundaries.
use super::{
    context::{self, tokenize},
    *,
};
use db::Read;
use gpui::{Context, Entity, EntityInputHandler, SharedString, Window};
use gpui_component::{
    highlighter::{Diagnostic, DiagnosticSeverity},
    input::InputState,
};
use std::ops::Range;

pub struct Draft {
    pub text: SharedString,
    pub range: Range<usize>,
    pub dialect: Dialect,
}
impl Draft {
    pub fn capture(
        editor: &Entity<InputState>,
        dialect: Dialect,
        all: bool,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        editor.update(cx, |v, cx| {
            let text = v.value();
            let range = if let Some(sel) = v
                .selected_text_range(false, w, cx)
                .filter(|s| !s.range.is_empty())
            {
                let rope = v.text();
                rope.offset_utf16_to_offset(sel.range.start)
                    ..rope.offset_utf16_to_offset(sel.range.end)
            } else if all {
                0..text.len()
            } else {
                context::statement_span(&text, v.cursor(), dialect)
            };
            Self {
                text,
                range,
                dialect,
            }
        })
    }
    pub fn sql(&self) -> &str {
        &self.text[self.range.clone()]
    }
    pub fn parameters(&self) -> Vec<String> {
        let mut names = vec![];
        for (_, name) in placeholders(self.sql(), self.dialect) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
    pub fn bind(
        &self,
        schema: Option<String>,
        values: &HashMap<String, String>,
        single: bool,
    ) -> Vec<Statement> {
        let sql = self.sql();
        let ranges = if single {
            std::iter::once(0..sql.len()).collect()
        } else {
            context::batches(sql, self.dialect)
        };
        ranges
            .into_iter()
            .map(|range| {
                let raw = &sql[range.clone()];
                let mut cursor = 0;
                let mut prepared = String::new();
                let mut changes = vec![];
                if !values.is_empty() {
                    for (span, name) in placeholders(raw, self.dialect) {
                        let Some(value) = values.get(&name) else {
                            continue;
                        };
                        prepared.push_str(&raw[cursor..span.start]);
                        let start = prepared.len();
                        prepared.push_str(value);
                        cursor = span.end;
                        changes.push((start..prepared.len(), span));
                    }
                }
                prepared.push_str(&raw[cursor..]);
                Statement {
                    request: Read {
                        sql: prepared.clone(),
                        schema: schema.clone(),
                        ..Default::default()
                    },
                    map: Some(SourceMap {
                        text: self.text.clone(),
                        base: self.range.start + range.start,
                        prepared,
                        changes,
                    }),
                }
            })
            .collect()
    }
}

pub(super) fn placeholders(sql: &str, d: Dialect) -> Vec<(Range<usize>, String)> {
    if matches!(d, Dialect::Mongo | Dialect::Redis) {
        return Vec::new();
    }
    let tokens = tokenize(sql, 0, d, true).unwrap_or_default();
    tokens
        .windows(2)
        .filter_map(|pair| {
            let (colon, id) = (&pair[0], &pair[1]);
            if colon.key != ":"
                || colon.span.end != id.span.start
                || id.key == "id"
                || !id.name.starts_with(|c: char| c.is_alphabetic() || c == '_')
                || !id.name.chars().all(|c| c.is_alphanumeric() || c == '_')
            {
                return None;
            }
            // PostgreSQL array slices such as a[1:upper] and a[:upper].
            if d == Pg
                && sql[..colon.span.start]
                    .ends_with(|c: char| c.is_alphanumeric() || matches!(c, '[' | ']'))
            {
                return None;
            }
            Some((colon.span.start..id.span.end, id.name.clone()))
        })
        .collect()
}

pub struct Statement {
    pub request: Read,
    map: Option<SourceMap>,
}

struct SourceMap {
    text: SharedString,
    base: usize,
    prepared: String,
    changes: Vec<(Range<usize>, Range<usize>)>,
}
impl SourceMap {
    fn original(&self, offset: usize) -> usize {
        let mut diff = 0isize;
        for (now, raw) in &self.changes {
            if offset < now.start {
                break;
            }
            if now.contains(&offset) {
                return self.base + raw.start;
            }
            diff = raw.end as isize - now.end as isize;
        }
        self.base + offset.saturating_add_signed(diff)
    }
}

impl Statement {
    pub fn plain(request: Read) -> Self {
        Self { request, map: None }
    }
    pub fn original_sql(&self) -> String {
        match &self.map {
            Some(map) => map.text[map.base..map.original(map.prepared.len())].to_string(),
            None => self.request.sql.clone(),
        }
    }
    pub fn problem(&self, error: anyhow::Error, cancelled: bool) -> Problem {
        if error.is::<db::console::SessionEnded>() {
            return Problem::message(if cancelled {
                format!("{} · {}", tr::query_cancelled(), tr::console_disconnected())
            } else {
                format!("{error:#}")
            });
        }
        if cancelled {
            return Problem::message(tr::query_cancelled());
        }
        let sql = self
            .map
            .as_ref()
            .map_or(self.request.sql.as_str(), |m| m.prepared.as_str());
        let (mut message, offset) = describe(&error, sql);
        let mut mark = None;
        if let (Some(map), Some(pos)) = (&self.map, offset) {
            let text = &map.text;
            let pos = map
                .original(sql.floor_char_boundary(pos.min(sql.len())))
                .min(text.len());
            let span = word_span(text, pos);
            let line = text[..span.start].bytes().filter(|b| *b == b'\n').count() + 1;
            let col = text[..span.start]
                .rsplit('\n')
                .next()
                .unwrap_or("")
                .chars()
                .count()
                + 1;
            message = tr::sql_location(line, col, &message);
            mark = Some((text.clone(), span));
        }
        Problem {
            message,
            mark,
            previous: false,
        }
    }
}

pub struct Problem {
    pub previous: bool,
    pub message: String,
    mark: Option<(SharedString, Range<usize>)>,
}
impl Problem {
    /// Keep the native driver code, detail and hint in grid errors too.
    pub fn database_message(error: &anyhow::Error) -> String {
        describe(error, "").0
    }

    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            previous: false,
            mark: None,
        }
    }
    pub fn mark(&self, editor: &Entity<InputState>, cx: &mut Context<Workspace>) {
        let Some((text, range)) = &self.mark else {
            return;
        };
        editor.update(cx, |v, cx| {
            if v.text() != text.as_ref() {
                return;
            }
            let r =
                v.text().offset_to_position(range.start)..v.text().offset_to_position(range.end);
            if let Some(set) = v.diagnostics_mut() {
                set.clear();
                set.push(
                    Diagnostic::new(r, self.message.clone())
                        .with_severity(DiagnosticSeverity::Error),
                );
            }
            cx.notify();
        });
    }
    pub fn jump(&self, editor: &Entity<InputState>, w: &mut Window, cx: &mut Context<Workspace>) {
        if let Some((text, range)) = &self.mark {
            editor.update(cx, |v, cx| {
                if v.text() == text.as_ref() {
                    v.set_cursor_position(v.text().offset_to_position(range.start), w, cx);
                }
            });
        }
    }
}
pub(super) fn word_span(text: &str, offset: usize) -> Range<usize> {
    let mut start = text.floor_char_boundary(offset.min(text.len()));
    if start == text.len() {
        start = text.floor_char_boundary(start.saturating_sub(1));
    }
    let token = &text[start..];
    let len = token
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum::<usize>();
    start..start + len.max(token.chars().next().map_or(0, char::len_utf8))
}

fn line_start(sql: &str, line: usize) -> Option<usize> {
    if line == 0 {
        return None;
    }
    std::iter::once(0)
        .chain(sql.match_indices('\n').map(|(i, _)| i + 1))
        .nth(line - 1)
}
fn describe(error: &anyhow::Error, sql: &str) -> (String, Option<usize>) {
    if let Some(pg) = error
        .downcast_ref::<postgres::Error>()
        .and_then(|e| e.as_db_error())
    {
        let mut message = format!("SQLSTATE {} · {}", pg.code().code(), pg.message());
        for detail in [pg.detail(), pg.hint()].into_iter().flatten() {
            message.push_str(" · ");
            message.push_str(detail);
        }
        let offset = match pg.position() {
            Some(postgres::error::ErrorPosition::Original(pos)) => {
                let char_offset = (*pos as usize).saturating_sub(1);
                Some(
                    sql.char_indices()
                        .nth(char_offset)
                        .map_or(sql.trim_end_matches(';').len(), |(i, _)| i),
                )
            }
            _ => None,
        };
        return (message, offset);
    }
    if let Some(rusqlite::Error::SqlInputError {
        msg, offset, error, ..
    }) = error.downcast_ref::<rusqlite::Error>()
    {
        return (
            format!("SQLite {} · {msg}", error.extended_code),
            usize::try_from(*offset).ok(),
        );
    }
    if let Some(mysql::Error::MySqlError(e)) = error.downcast_ref::<mysql::Error>() {
        let offset = e
            .message
            .rsplit_once(" at line ")
            .and_then(|(_, n)| n.parse().ok())
            .and_then(|n| line_start(sql, n));
        return (
            format!("SQLSTATE {} · {} · {}", e.state, e.code, e.message),
            offset,
        );
    }
    if let Some(tiberius::error::Error::Server(e)) = error.downcast_ref::<tiberius::error::Error>()
    {
        return (
            format!("SQL Server {} · {} · {}", e.code(), e.state(), e.message()),
            line_start(sql, e.line() as usize),
        );
    }
    let message = format!("{error:#}");
    let offset = parser_offset(&message, sql);
    (message, offset)
}
pub(super) fn parser_offset(message: &str, sql: &str) -> Option<usize> {
    let (_, location) = message.rsplit_once("Line: ")?;
    let (line, column) = location.split_once(", Column: ")?;
    let start = line_start(sql, line.parse().ok()?)?;
    let column = column
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse::<usize>()
        .ok()?;
    Some(
        sql[start..]
            .char_indices()
            .nth(column.saturating_sub(1))
            .map_or(sql.len(), |(i, _)| start + i),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placeholders_ignore_casts_strings_comments_and_slices() {
        let sql =
            "SELECT :id::int, ':not', $tag$:name$tag$, a[1:end], a[:upper], :имя, :id -- :end";
        let d = Draft {
            text: sql.into(),
            range: 0..sql.len(),
            dialect: Pg,
        };
        assert_eq!(d.parameters(), ["id", "имя"]);
        let items = d.bind(
            Some("archive".into()),
            &HashMap::from([
                ("id".into(), "12500".into()),
                ("имя".into(), "E'Вася'".into()),
            ]),
            false,
        );
        assert!(items[0].request.sql.starts_with("SELECT 12500::int"));
        let map = items[0].map.as_ref().unwrap();
        assert_eq!(
            map.original(map.prepared.find("Вася").unwrap()),
            sql.find(":имя").unwrap()
        );
        assert_eq!(
            map.original(map.prepared.rfind("12500").unwrap()),
            sql.rfind(":id").unwrap()
        );
    }
    #[test]
    fn unicode_selection_keeps_error_on_original_word() {
        let text = "SELECT '🔵';\nSELECT :value, wrong_name;";
        let d = Draft {
            text: text.into(),
            range: text.find('\n').unwrap()..text.len(),
            dialect: Sqlite,
        };
        let statements = d.bind(
            None,
            &HashMap::from([("value".into(), Sqlite.text_literal("Мир!"))]),
            false,
        );
        let s = &statements[0];
        let error = Source::demo().query(&s.request.sql).unwrap_err();
        let problem = s.problem(error, false);
        let (_, span) = problem.mark.unwrap();
        assert_eq!(&text[span], "wrong_name");
    }
}
