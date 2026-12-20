//! Argument help shares the connection's metadata cache with completion and hover.
use super::{
    Dialect, Index, Kind,
    context::{Query, Token, tokenize},
};
use std::ops::Range;

struct Call<'a> {
    name: &'a Token,
    schema: Option<&'a Token>,
    argument: usize,
}

fn enclosing_call(q: &Query) -> Option<Call<'_>> {
    // Strings and comments are already opaque to the SQL tokenizer.
    let tokens = &q.before;
    let mut nested = 0usize;
    let mut argument = 0;
    for (i, t) in tokens.iter().enumerate().rev() {
        match t.key.as_str() {
            ")" | "]" => nested += 1,
            "(" | "[" if nested > 0 => nested -= 1,
            "," if nested == 0 => argument += 1,
            "(" if nested == 0 => {
                let name = &tokens[i.checked_sub(1)?];
                if !name.ident()
                    || matches!(
                        name.key.as_str(),
                        "SELECT"
                            | "IN"
                            | "VALUES"
                            | "FROM"
                            | "JOIN"
                            | "WHERE"
                            | "AS"
                            | "OVER"
                            | "BY"
                            | "ON"
                            | "AND"
                            | "OR"
                            | "NOT"
                            | "WHEN"
                            | "EXISTS"
                            | "FILTER"
                    )
                {
                    continue;
                }
                let schema = if i >= 3 && tokens[i - 2].key == "." && tokens[i - 3].ident() {
                    Some(&tokens[i - 3])
                } else {
                    None
                };
                return Some(Call {
                    name,
                    schema,
                    argument,
                });
            }
            _ => {}
        }
    }
    None
}

fn arguments(args: &str, d: Dialect) -> Vec<&str> {
    let mut list = Vec::new();
    let mut start = 0;
    for t in tokenize(args, 0, d, true).unwrap_or_default() {
        if t.key == "," && t.depth == 0 {
            list.push(args[start..t.span.start].trim());
            start = t.span.end;
        }
    }
    if start < args.len() {
        list.push(args[start..].trim());
    }
    list
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Variant {
    label: String,
    active: Range<usize>,
}
impl Variant {
    fn new(name: &str, args: &str, result: &str, current: usize, d: Dialect) -> Option<Self> {
        let args = arguments(args, d);
        let last = args.last()?;
        let variadic = last.contains('…') || last.to_ascii_uppercase().starts_with("VARIADIC ");
        if current >= args.len() && !variadic {
            return None;
        }
        let index = current.min(args.len() - 1);
        let mut label = format!("{name}(");
        let mut active = 0..0;
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                label.push_str(", ");
            }
            let pos = label.len();
            label.push_str(arg);
            if i == index {
                active = pos..label.len();
            }
        }
        label.push(')');
        if !result.is_empty() {
            label.push_str(" → ");
            label.push_str(result);
        }
        Some(Self { label, active })
    }
}

pub(super) struct Hint {
    choices: Vec<Variant>,
    selected: usize,
}
impl Hint {
    pub fn count(&self) -> usize {
        self.choices.len()
    }
    pub fn number(&self) -> usize {
        self.selected + 1
    }
    pub fn cycle(&mut self) {
        self.selected = (self.selected + 1) % self.choices.len();
    }
    pub fn carry_selection(&mut self, previous: &Hint) {
        if let Some(i) = self
            .choices
            .iter()
            .position(|v| v.label == previous.label())
        {
            self.selected = i;
        }
    }
    pub fn label(&self) -> &str {
        &self.choices[self.selected].label
    }
    // Crop around the active parameter, preserving UTF-8 boundaries and keeping the full label for hover.
    pub fn display(&self, width: usize) -> (String, Range<usize>) {
        let v = &self.choices[self.selected];
        let text = &v.label;
        if text.chars().count() <= width {
            return (text.clone(), v.active.clone());
        }
        let left = text[..v.active.start].chars().count();
        let size = text[v.active.clone()].chars().count();
        let available = width.saturating_sub(2).max(1);
        let begin = left
            .saturating_sub(available.saturating_sub(size) / 2)
            .min(text.chars().count().saturating_sub(available));
        let start = text.char_indices().nth(begin).map_or(0, |(i, _)| i);
        let end = text[start..]
            .char_indices()
            .nth(available)
            .map_or(text.len(), |(i, _)| start + i);
        let mut label = String::new();
        if start > 0 {
            label.push('…');
        }
        let active = label.len() + v.active.start.saturating_sub(start)
            ..label.len() + v.active.end.min(end).saturating_sub(start);
        label.push_str(&text[start..end]);
        if end < text.len() {
            label.push('…');
        }
        (label, active)
    }
}

impl Index {
    pub(super) fn signature(&self, q: &Query, scope: Option<&str>) -> Option<Hint> {
        let call = enclosing_call(q)?;
        let d = self.native;
        let mut choices = Vec::new();
        let matches = |token: &Token, value: &str| {
            if token.key == "id" {
                token.name == value
            } else {
                token.name.eq_ignore_ascii_case(value)
            }
        };
        let builtin = call
            .schema
            .is_none()
            .then(|| builtin_arguments(&call.name.key, d))
            .flatten();
        {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.load(&self.source, scope);
            if let Some(symbols) = &cache.symbols {
                for sym in &symbols.items {
                    if !matches(call.name, &sym.name)
                        || !matches!(
                            sym.kind,
                            Kind::Function | Kind::Procedure | Kind::Window | Kind::Aggregate
                        )
                        || !call.schema.map_or(sym.visible, |s| matches(s, &sym.schema))
                    {
                        continue;
                    }
                    if let Some(v) =
                        Variant::new(&sym.name, &sym.signature, &sym.result, call.argument, d)
                        && !choices.contains(&v)
                    {
                        choices.push(v);
                        if choices.len() >= 32 {
                            break;
                        }
                    }
                }
            }
        }
        if choices.is_empty()
            && let Some(args) = builtin
            && let Some(v) = Variant::new(&call.name.name, args, "", call.argument, d)
        {
            choices.push(v);
        }
        (!choices.is_empty()).then_some(Hint {
            choices,
            selected: 0,
        })
    }
}

pub(super) fn builtin_arguments(name: &str, d: Dialect) -> Option<&'static str> {
    use Dialect::*;
    Some(match name {
        "COUNT" => "expression",
        "COALESCE" => "value, …",
        "NULLIF" => "value, other",
        "MIN" | "MAX" | "AVG" | "SUM" | "ABS" | "LOWER" | "UPPER" | "TRIM" | "LENGTH" => {
            "expression"
        }
        "ROUND" => "number, digits",
        "CAST" => "expression AS type",
        "LEAD" | "LAG" => "value, offset, default",
        "SUBSTRING" => "text, start, length",
        "STRING_AGG" if matches!(d, Pg | Ms | DuckDb) => "value, separator",
        "DATE_TRUNC" | "DATE_PART" if matches!(d, Pg | DuckDb) => "unit, timestamp",
        "GENERATE_SERIES" if matches!(d, Pg | DuckDb) => "start, stop, step",
        "PG_TABLE_SIZE" | "PG_TOTAL_RELATION_SIZE" | "PG_RELATION_SIZE" if d == Pg => {
            "relation regclass"
        }
        "DATEADD" if d == Ms => "datepart, number, date",
        "DATEDIFF" if d == Ms => "datepart, startdate, enddate",
        "DATENAME" | "DATEPART" if d == Ms => "datepart, date",
        "CONVERT" | "TRY_CONVERT" if d == Ms => "type, expression, style",
        "TRY_CAST" if d == Ms => "expression AS type",
        "IIF" if d == Ms => "condition, true_value, false_value",
        "ISNULL" if d == Ms => "expression, replacement",
        "CHARINDEX" if d == Ms => "needle, text, start",
        "STRING_SPLIT" if d == Ms => "string, separator",
        "JSON_VALUE" | "JSON_QUERY" if d == Ms => "expression, path",
        "LEN" if d == Ms => "text",
        "DATE_FORMAT" | "STR_TO_DATE" if d.mysql() => "date, format",
        "IF" if d.mysql() => "condition, true_value, false_value",
        "IFNULL" if d.mysql() || d == Sqlite => "value, replacement",
        "STRFTIME" if d == Sqlite => "format, time, …",
        "INSTR" if d == Sqlite => "text, needle",
        "JSON_EXTRACT" if d.mysql() || d == Sqlite => "document, path, …",
        "JSON_OBJECT" if d.mysql() || d == Sqlite => "key, value, …",
        "GROUP_CONCAT" if d == Sqlite => "value, separator",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::*;
    #[test]
    fn cursor_tracks_the_innermost_call_and_its_own_separators() {
        for (d, sql, expected) in [
            (
                Pg,
                "SELECT public.fn(lower('a,b'), ARRAY[1,2], /* , */ val",
                Some(("public", "fn", 2)),
            ),
            (
                Pg,
                "SELECT coalesce((SELECT a FROM t), $$c,d$$, lower(name",
                Some(("", "lower", 0)),
            ),
            (
                Pg,
                "SELECT coalesce((1+2), lower(name), val",
                Some(("", "coalesce", 2)),
            ),
            (
                Pg,
                "SELECT coalesce('a,b', -- ,\n city",
                Some(("", "coalesce", 1)),
            ),
            (
                Ms,
                "SELECT [app].[order,now](1, DATEADD(day, 1, ",
                Some(("", "DATEADD", 2)),
            ),
            (
                Ms,
                "SELECT [app].[order,now](1, DATEADD(day, 1, t.d), ",
                Some(("app", "order,now", 2)),
            ),
            (
                Maria,
                "SELECT DATE_FORMAT(NOW(), ",
                Some(("", "DATE_FORMAT", 1)),
            ),
            (Sqlite, "SELECT strftime('%H,%M', ts)", None),
            (Sqlite, "SELECT * FROM t WHERE id IN (1, ", None),
        ] {
            let q = Query::parse(sql, sql.len(), d, false).unwrap();
            let found = enclosing_call(&q).map(|c| {
                (
                    c.schema.map_or("", |v| v.name.as_str()),
                    c.name.name.as_str(),
                    c.argument,
                )
            });
            assert_eq!(found, expected, "{sql}");
        }
    }
    #[test]
    fn argument_help_fits_long_quoted_and_variadic_signatures() {
        let args = "\"имя,фамилия\" text, val numeric(12,2), VARIADIC values text[]";
        let a = Variant::new("function_name", args, "text", 1, Pg).unwrap();
        assert_eq!(&a.label[a.active.clone()], "val numeric(12,2)");
        let b = Variant::new("function_name", args, "text", 8, Pg).unwrap();
        assert_eq!(&b.label[b.active.clone()], "VARIADIC values text[]");
        let mut h = Hint {
            choices: vec![a, b],
            selected: 0,
        };
        for width in 0..96 {
            let (line, range) = h.display(width);
            assert!(line.get(range.clone()).is_some());
            if width > 22 {
                assert_eq!(&line[range], "val numeric(12,2)");
            }
        }
        h.cycle();
        assert_eq!(h.number(), 2);
        h.cycle();
        assert_eq!(h.number(), 1);
        assert!(Variant::new("no_args", "", "int", 0, Pg).is_none());
        assert!(Variant::new("one", "int", "int", 1, Pg).is_none());
    }
}
