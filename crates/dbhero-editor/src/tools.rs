//! Syntax checks and formatting run locally after taking an editor snapshot.
use super::{
    context::{segments, tokenize},
    draft::{placeholders, word_span},
    *,
};
use dbhero_engine::error::parser_offset;
use gpui::{Context, EntityInputHandler, Window};
use gpui_component::highlighter::{Diagnostic, DiagnosticSeverity};
use sqlparser::{
    dialect::{
        Dialect as ParserDialect, DuckDbDialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect,
        SQLiteDialect,
    },
    parser::Parser,
    tokenizer::{Token, Tokenizer, Whitespace},
};
use std::ops::Range;

fn dialect(d: Dialect) -> &'static dyn ParserDialect {
    match d {
        Ms => &MsSqlDialect {},
        Mysql | Maria => &MySqlDialect {},
        Sqlite => &SQLiteDialect {},
        DuckDb => &DuckDbDialect {},
        _ => &PostgreSqlDialect {},
    }
}
fn significant(sql: &str, d: Dialect) -> Option<Vec<Token>> {
    Some(
        Tokenizer::new(dialect(d), sql)
            .tokenize()
            .ok()?
            .into_iter()
            .filter_map(|mut token| {
                match &mut token {
                    Token::Whitespace(
                        Whitespace::Space | Whitespace::Newline | Whitespace::Tab,
                    ) => return None,
                    Token::Word(word)
                        if word.quote_style.is_none()
                            && word.keyword != sqlparser::keywords::Keyword::NoKeyword =>
                    {
                        word.value.make_ascii_uppercase()
                    }
                    _ => (),
                }
                Some(token)
            })
            .collect(),
    )
}
fn formatted(sql: &str, d: Dialect, indent: u8, uppercase: bool) -> Option<String> {
    use sqlformat::{FormatOptions, Indent, QueryParams, format};
    let params = placeholders(sql, d);
    let options = FormatOptions {
        dialect: match d {
            Pg | DuckDb => sqlformat::Dialect::PostgreSql,
            Ms => sqlformat::Dialect::SQLServer,
            _ => sqlformat::Dialect::Generic,
        },
        indent: Indent::Spaces(indent),
        uppercase: None,
        max_inline_arguments: Some(54),
        max_inline_top_level: Some(75),
        joins_as_top_level: true,
        ..Default::default()
    };
    let mut result = format(sql, &QueryParams::Named(vec![]), &options);
    if uppercase {
        let tokens = tokenize(&result, 0, d, true)?;
        let mut previous = "";
        for t in &tokens {
            if !matches!(previous, ":" | ".")
                && matches!(
                    t.key.as_str(),
                    "SELECT"
                        | "FROM"
                        | "AS"
                        | "WHERE"
                        | "JOIN"
                        | "FULL"
                        | "LEFT"
                        | "INNER"
                        | "OUTER"
                        | "RIGHT"
                        | "CROSS"
                        | "ON"
                        | "USING"
                        | "GROUP"
                        | "BY"
                        | "HAVING"
                        | "ORDER"
                        | "ASC"
                        | "DESC"
                        | "TOP"
                        | "LIMIT"
                        | "OFFSET"
                        | "FETCH"
                        | "NEXT"
                        | "ONLY"
                        | "ROWS"
                        | "OR"
                        | "AND"
                        | "NOT"
                        | "EXISTS"
                        | "LIKE"
                        | "ILIKE"
                        | "IS"
                        | "BETWEEN"
                        | "NULL"
                        | "DISTINCT"
                        | "IN"
                        | "WITH"
                        | "RECURSIVE"
                        | "CASE"
                        | "ELSE"
                        | "WHEN"
                        | "THEN"
                        | "END"
                        | "UNION"
                        | "ALL"
                        | "WINDOW"
                        | "OVER"
                        | "PARTITION"
                        | "FILTER"
                        | "INTERSECT"
                        | "EXCEPT"
                        | "EXPLAIN"
                        | "ANALYZE"
                )
            {
                result[t.span.clone()].make_ascii_uppercase();
            }
            previous = &t.key;
        }
    }
    if sql.ends_with('\n') && !result.ends_with('\n') {
        result.push('\n');
    }
    let names =
        |items: Vec<(Range<usize>, String)>| items.into_iter().map(|(_, n)| n).collect::<Vec<_>>();
    // Reject edits that alter operators, identifiers, comments, literals or :parameters.
    if significant(sql, d)? != significant(&result, d)?
        || names(params) != names(placeholders(&result, d))
        || segments(sql, d).len() != segments(&result, d).len()
    {
        #[cfg(test)]
        eprintln!("Rejected: {result:?}");
        return None;
    }
    Some(result)
}

fn syntax_errors(text: &str, d: Dialect) -> Vec<(Range<usize>, String)> {
    if !d.checks_syntax() || text.len() > 128 * 1024 {
        return vec![];
    }
    let mut errors = vec![];
    for span in segments(text, d).into_iter().take(64) {
        let sql = &text[span.clone()];
        let tokens = tokenize(sql, 0, d, true).unwrap_or_default();
        // The generic parser rejects valid SQL Server extensions, including
        // FOR XML RAW, ROOT, TYPE and procedure bodies. Let the server check them.
        if d == Ms
            && (tokens
                .windows(2)
                .any(|p| p[0].key == "FOR" && matches!(p[1].key.as_str(), "XML" | "JSON"))
                || tokens
                    .iter()
                    .any(|t| context::showplan_name(&t.key).is_some())
                || tokens
                    .first()
                    .is_some_and(|t| matches!(t.key.as_str(), "EXEC" | "EXECUTE" | "DECLARE"))
                || tokens.iter().take(4).any(|t| {
                    matches!(
                        t.key.as_str(),
                        "PROC" | "PROCEDURE" | "TRIGGER" | "FUNCTION"
                    )
                }))
        {
            continue;
        }
        if tokens.len() > 2048 || tokens.iter().any(|t| t.depth > 48) {
            continue;
        }
        // Preserve the character offsets of named parameters with a neutral value.
        let mut normalized = sql.to_owned();
        for (range, _) in placeholders(sql, d).into_iter().rev() {
            let width = sql[range.clone()].chars().count();
            normalized.replace_range(range, &format!("{:width$}", "0"));
        }
        if let Err(e) = Parser::parse_sql(dialect(d), &normalized) {
            let message = e.to_string();
            let offset =
                parser_offset(&message, sql).unwrap_or_else(|| sql.trim_end_matches(';').len());
            let range = word_span(sql, offset);
            if range.is_empty() {
                continue;
            }
            errors.push((span.start + range.start..span.start + range.end, message));
            if errors.len() >= 12 {
                break;
            }
        }
    }
    errors
}
pub trait ToolsHost: EditorHost + CompletionHost {
    fn validate_later(&mut self, id: usize, cx: &mut Context<Self>) {
        if !self.options(cx).syntax_check {
            return;
        }
        let d = self.language().native;
        let Some(console) = self
            .docs_mut()
            .iter_mut()
            .find(|d| d.id() == id)
            .and_then(|d| d.sql_console_mut())
        else {
            return;
        };
        let editor = console.editor().clone();
        let text = editor.read(cx).text().clone();
        console.set_validation(Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(480))
                .await;
            let source = text.clone();
            let errors = cx
                .background_executor()
                .spawn(async move {
                    if source.len() > 128 * 1024 {
                        return vec![];
                    }
                    syntax_errors(&source.to_string(), d)
                })
                .await;
            let _ = editor.update(cx, |v, cx| {
                if v.text() != &text {
                    return;
                }
                if let Some(set) = v.diagnostics_mut() {
                    set.clear();
                    for (range, message) in errors {
                        let r = text.offset_to_position(range.start)
                            ..text.offset_to_position(range.end);
                        set.push(
                            Diagnostic::new(r, message).with_severity(DiagnosticSeverity::Warning),
                        );
                    }
                }
                cx.notify();
            });
        })));
    }
    fn format_sql(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.language().native.can_format() {
            return;
        }
        self.dismiss_completion(cx);
        let Some(c) = self.doc().sql_console() else {
            return;
        };
        let editor = c.editor().clone();
        let draft = Draft::capture(&editor, self.language().native, true, w, cx);
        if draft.sql().trim().is_empty() {
            return;
        }
        let id = self.doc().id();
        let prefs = self.options(cx);
        let work = cx.background_executor().spawn(async move {
            let result = formatted(draft.sql(), draft.dialect, prefs.indent, prefs.uppercase);
            (draft, result)
        });
        cx.spawn_in(w, async move |view, cx| {
            let (draft, result) = work.await;
            let _ = cx.update(|w, cx| {
                view.update(cx, |s, cx| {
                    if s.doc().id() != id || editor.read(cx).text() != draft.text.as_ref() {
                        return;
                    }
                    let Some(sql) = result else {
                        s.doc_mut().set_error(Problem::message(tr::format_unsafe()));
                        cx.notify();
                        return;
                    };
                    if sql == draft.sql() {
                        return;
                    }
                    s.completion_mut().ignore_edit(editor.entity_id());
                    editor.update(cx, |input, cx| {
                        let text = input.text();
                        let range = text.offset_to_offset_utf16(draft.range.start)
                            ..text.offset_to_offset_utf16(draft.range.end);
                        input.replace_text_in_range(Some(range), &sql, w, cx);
                        input.focus(w, cx);
                    });
                })
            });
        })
        .detach();
    }
}
impl<V: EditorHost> ToolsHost for V {}

#[cfg(test)]
mod tests {
    use super::{formatted, syntax_errors};
    use crate::Dialect::*;
    #[test]
    fn format_preserves_quoted_names_and_literals() {
        for (d, sql) in [
            (
                Pg,
                "select 'a;b', now() from public.t where id = :v and name = 'x';",
            ),
            (Sqlite, "select \"mixed Name\", id from t where id = 1;"),
            (
                Maria,
                "select \x60some name\x60, amount from \x60t\x60 order by amount desc;",
            ),
            (Ms, "select top 10 [ID] from [dbo].[orders] order by [ID];"),
        ] {
            let result = formatted(sql, d, 2, true).unwrap_or_else(|| panic!("{sql}"));
            assert!(result.starts_with("SELECT"), "{result}");
            assert_eq!(formatted(&result, d, 2, true).unwrap(), result);
        }
    }
    #[test]
    fn diagnostics_are_scoped_to_statements() {
        let text = "SELECT 'привет'; SELECT id FROM orders WHERE id = :парам; SELECT (1 + );";
        let errors = syntax_errors(text, Pg);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(&text[errors[0].0.clone()], ")");
        assert!(syntax_errors("SELECT [id] FROM [dbo].[orders]\nGO\nSELECT 2", Ms).is_empty());
    }
}
