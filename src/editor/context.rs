use super::Dialect;
use std::ops::Range;

#[derive(Clone, Debug)]
pub struct Token {
    pub name: String,
    pub key: String,
    pub span: Range<usize>,
    pub(super) depth: usize,
}
impl Token {
    pub fn ident(&self) -> bool {
        self.key == "id"
            || self
                .name
                .starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
    }
}

#[derive(Default, Debug)]
pub struct Binding {
    pub schema: Option<String>,
    pub table: String,
    pub alias: String,
    pub fields: Vec<String>,
}

pub struct Query {
    pub prefix: String,
    pub range: Range<usize>,
    pub quoted: bool,
    pub qualifier: Option<String>,
    pub before: Vec<Token>,
    pub bindings: Vec<Binding>,
    pub ctes: Vec<Binding>,
    pub aliases: Vec<String>,
    pub nested: bool,
    pub has_paren: bool,
}

fn lex(sql: &str, pos: usize, d: Dialect) -> Option<Vec<Token>> {
    tokenize(sql, pos, d, false)
}

// Keep separators outside literals and comments when locating a runnable statement.
#[cfg(test)]
pub fn statement(sql: &str, cursor: usize, d: Dialect) -> &str {
    &sql[statement_span(sql, cursor, d)]
}
pub fn statement_span(sql: &str, cursor: usize, d: Dialect) -> Range<usize> {
    let list = segments(sql, d);
    if d == Dialect::Redis {
        // A blank or commented line must never run an adjacent command.
        return list
            .into_iter()
            .find(|r| {
                (r.start <= cursor && cursor <= r.end)
                    || (cursor < r.start
                        && sql[cursor..r.start]
                            .bytes()
                            .all(|b| matches!(b, b' ' | b'\t')))
            })
            .unwrap_or(cursor..cursor);
    }
    let sample = list
        .iter()
        .find(|r| cursor <= r.end)
        .or_else(|| list.last());
    sample.cloned().unwrap_or(0..sql.len())
}

pub fn segments(sql: &str, d: Dialect) -> Vec<Range<usize>> {
    ranges(sql, d, false)
}

// For a selection / Run Script, a T-SQL batch is the unit of execution.
// In particular, DECLARE variables only live until the end of their batch.
pub fn batches(sql: &str, d: Dialect) -> Vec<Range<usize>> {
    ranges(sql, d, true)
}

pub fn showplan_name(word: &str) -> Option<&'static str> {
    match word {
        "SHOWPLAN_ALL" => Some("SHOWPLAN_ALL"),
        "SHOWPLAN_TEXT" => Some("SHOWPLAN_TEXT"),
        "SHOWPLAN_XML" => Some("SHOWPLAN_XML"),
        _ => None,
    }
}

pub fn showplan_off(sql: &str, mode: &str) -> bool {
    let tokens = tokenize(sql, 0, Dialect::Ms, true).unwrap_or_default();
    tokens
        .iter()
        .filter(|t| t.key != ";")
        .map(|t| t.key.as_str())
        .eq(["SET", mode, "OFF"])
}

fn ranges(sql: &str, d: Dialect, batch: bool) -> Vec<Range<usize>> {
    if d == Dialect::Redis {
        return super::redis::segments(sql);
    }
    let tokens = tokenize(sql, 0, d, true).unwrap_or_default();
    let mut list = Vec::new();
    let mut start: Option<usize> = None;
    let ms = d == Dialect::Ms;
    let mut definition = false;
    let mut block = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        // A SQL Server batch separator must be the only command on its line.
        if ms && t.key == "GO" && alone_on_line(sql, &t.span) {
            if let Some(from) = start.take() {
                list.push(tokens[from].span.start..tokens[i - 1].span.end);
            }
            definition = false;
            block = 0;
            i += 1;
            continue;
        }
        if t.key == ";" && start.is_none() {
            i += 1;
            continue;
        }
        if start.is_none() && ms && matches!(t.key.as_str(), "CREATE" | "ALTER") {
            let k = if at(&tokens, i + 1) == "OR" && at(&tokens, i + 2) == "ALTER" {
                i + 3
            } else {
                i + 1
            };
            definition = matches!(
                at(&tokens, k),
                "PROC" | "PROCEDURE" | "FUNCTION" | "TRIGGER" | "VIEW"
            );
        }
        if ms
            && !definition
            && block == 0
            && t.key == "SET"
            && showplan_name(at(&tokens, i + 1)).is_some()
            && matches!(at(&tokens, i + 2), "ON" | "OFF")
            && tokens.get(i + 3).is_none_or(|next| {
                next.key == ";" || sql[tokens[i + 2].span.end..next.span.start].contains('\n')
            })
            && (start.is_none()
                || at(&tokens, i - 1) == ";"
                || sql[tokens[i - 1].span.end..t.span.start].contains('\n'))
        {
            // SQL Server requires the directive to be the only statement in a batch.
            if let Some(from) = start.take() {
                list.push(tokens[from].span.start..tokens[i - 1].span.end);
            }
            i += 3;
            if at(&tokens, i) == ";" {
                i += 1;
            }
            list.push(t.span.start..tokens[i - 1].span.end);
            continue;
        }
        let first = *start.get_or_insert(i);
        if t.depth == 0 {
            match t.key.as_str() {
                "BEGIN" if d == Dialect::Pg && at(&tokens, i + 1) == "ATOMIC" => block += 1,
                "BEGIN"
                    if d == Dialect::Cassandra
                        && (at(&tokens, i + 1) == "BATCH"
                            || matches!(at(&tokens, i + 1), "UNLOGGED" | "COUNTER")
                                && at(&tokens, i + 2) == "BATCH") =>
                {
                    block += 1
                }
                "APPLY" if d == Dialect::Cassandra && at(&tokens, i + 1) == "BATCH" => {
                    block = block.saturating_sub(1)
                }
                "BEGIN"
                    if ms
                        && !matches!(
                            at(&tokens, i + 1),
                            "TRAN" | "TRANSACTION" | "DISTRIBUTED" | "DIALOG" | "CONVERSATION"
                        ) =>
                {
                    block += 1
                }
                "BEGIN"
                    if (d == Dialect::Sqlite || d.mysql())
                        && (at(&tokens, first) == "CREATE" || block > 0) =>
                {
                    block += 1
                }
                "CASE" if block > 0 => block += 1,
                "END"
                    if d.mysql()
                        && matches!(at(&tokens, i + 1), "IF" | "LOOP" | "WHILE" | "REPEAT") => {}
                "END" => block = block.saturating_sub(1),
                _ => {}
            }
        }
        if t.key == ";" && t.depth == 0 && !definition && block == 0 && (!batch || !ms) {
            list.push(tokens[first].span.start..t.span.end);
            start = None;
        }
        i += 1;
    }
    if let Some(from) = start {
        list.push(tokens[from].span.start..tokens.last().unwrap().span.end);
    }
    list
}

fn alone_on_line(sql: &str, span: &Range<usize>) -> bool {
    sql[..span.start]
        .rsplit('\n')
        .next()
        .unwrap_or("")
        .trim()
        .is_empty()
        && sql[span.end..]
            .split('\n')
            .next()
            .unwrap_or("")
            .split("--")
            .next()
            .unwrap_or("")
            .trim()
            .is_empty()
}

pub(crate) fn tokenize(sql: &str, pos: usize, d: Dialect, script: bool) -> Option<Vec<Token>> {
    let mut out = vec![];
    let mut i = 0;
    let mut depth = 0usize;
    let b = sql.as_bytes();
    let mongo = d == Dialect::Mongo;
    while i < b.len() {
        let start = i;
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let rest = &sql[i..];
        let line_comment =
            rest.starts_with("--") && (!d.mysql() || b.get(i + 2).is_none_or(|next| *next <= b' '));
        if line_comment
            || (mongo || d == Dialect::Cassandra) && rest.starts_with("//")
            || (d.mysql() || d == Dialect::ClickHouse) && c == b'#'
        {
            i += rest.find('\n').unwrap_or(rest.len());
            if start < pos && pos <= i {
                return None;
            }
            continue;
        }
        if rest.starts_with("/*") {
            i += 2;
            let mut level = 1;
            while i < b.len() && level > 0 {
                if b[i..].starts_with(b"*/") {
                    level -= 1;
                    i += 2;
                } else if b[i..].starts_with(b"/*") && matches!(d, Dialect::Pg | Dialect::Ms) {
                    level += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if start < pos && (pos < i || level > 0) {
                return None;
            }
            // Versioned comments can be entire statements, e.g. a MySQL
            // dump's SET directives. Preserve them as opaque SQL, and pass
            // unterminated comments to the engine for a proper diagnostic.
            if script
                && (level > 0 || d.mysql() && (rest.starts_with("/*!") || rest.starts_with("/*M!")))
            {
                out.push(Token {
                    key: "literal".into(),
                    name: sql[start..i].to_owned(),
                    span: start..i,
                    depth,
                });
            }
            continue;
        }
        let mut name = None;
        let key;
        if c == b'$'
            && matches!(
                d,
                Dialect::Pg | Dialect::DuckDb | Dialect::ClickHouse | Dialect::Cassandra
            )
            && let Some(n) = rest[1..].find('$')
            && rest[1..1 + n]
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_')
        {
            let tag = &rest[..n + 2];
            i += tag.len();
            let end = sql[i..].find(tag);
            i = end.map_or(sql.len(), |x| i + x + tag.len());
            if start < pos && (pos < i || end.is_none()) {
                return None;
            }
            key = "literal".into();
        } else if matches!(c, b'\'' | b'"' | 96)
            || c == b'[' && matches!(d, Dialect::Ms | Dialect::Sqlite)
        {
            let end = if c == b'[' { b']' } else { c };
            let literal = c == b'\'' || mongo || c == b'"' && d.mysql();
            let escapes = mongo
                || d.mysql()
                || d == Dialect::ClickHouse
                || d == Dialect::Pg && start > 0 && matches!(b[start - 1], b'e' | b'E');
            i += 1;
            let mut closed = false;
            while i < b.len() {
                if escapes && b[i] == b'\\' {
                    i = (i + 2).min(b.len());
                    continue;
                }
                if b[i] == end {
                    i += 1;
                    if b.get(i) != Some(&end) {
                        closed = true;
                        break;
                    }
                }
                i += 1;
            }
            if literal {
                if start < pos && (pos < i || !closed) {
                    return None;
                }
                key = "literal".into();
            } else {
                let q = end as char;
                name = Some(
                    sql[start + 1..i - usize::from(closed)]
                        .replace(&format!("{q}{q}"), &q.to_string()),
                );
                key = "id".into();
            }
        } else if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'@') || c >= 128 {
            i += 1;
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || matches!(b[i], b'_' | b'$' | b'@')
                    || b[i] >= 128)
            {
                i += 1
            }
            key = sql[start..i].to_ascii_uppercase();
        } else {
            if c == b';' && !script {
                if i >= pos {
                    break;
                }
                out.clear();
                depth = 0;
                i += 1;
                continue;
            }
            if c == b')' {
                depth = depth.saturating_sub(1);
            }
            i += if rest.starts_with("::") { 2 } else { 1 };
            key = sql[start..i].into();
        }
        out.push(Token {
            name: name.unwrap_or_else(|| sql[start..i].to_owned()),
            key,
            span: start..i,
            depth,
        });
        if c == b'(' {
            depth += 1;
        }
    }
    Some(out)
}

fn at(tokens: &[Token], i: usize) -> &str {
    tokens.get(i).map_or("", |t| t.key.as_str())
}
fn alias(t: &Token) -> bool {
    t.ident()
        && !matches!(
            t.key.as_str(),
            "ON" | "USING"
                | "WHERE"
                | "PREWHERE"
                | "FINAL"
                | "SAMPLE"
                | "JOIN"
                | "LEFT"
                | "RIGHT"
                | "FULL"
                | "OUTER"
                | "CROSS"
                | "INNER"
                | "NATURAL"
                | "GROUP"
                | "HAVING"
                | "ORDER"
                | "LIMIT"
                | "OFFSET"
                | "UNION"
                | "WINDOW"
                | "FETCH"
                | "EXCEPT"
                | "INTERSECT"
                | "SET"
                | "VALUES"
                | "RETURNING"
                | "FOR"
                | "AS"
                | "WITH"
        )
}

fn projection(tokens: &[Token], depth: usize) -> Vec<String> {
    let mut fields = vec![];
    let mut last = None;
    let mut select = false;
    for t in tokens.iter().filter(|t| t.depth == depth) {
        match t.key.as_str() {
            "SELECT" => select = true,
            "FROM" => break,
            "," => {
                if let Some(name) = last.take() {
                    fields.push(name);
                }
            }
            _ if select => last = t.ident().then(|| t.name.clone()),
            _ => {}
        }
    }
    fields.extend(last);
    fields
}

impl Query {
    pub fn parse(sql: &str, pos: usize, d: Dialect, hover: bool) -> Option<Self> {
        if !sql.is_char_boundary(pos) {
            return None;
        }
        if d == Dialect::Redis {
            return super::redis::at(sql, pos, hover);
        }
        let tokens = lex(sql, pos, d)?;
        let current = tokens.iter().find(|t| {
            (t.span.start < pos || hover && t.span.start == pos) && t.span.end >= pos && t.ident()
        });
        if hover && current.is_none() {
            return None;
        }
        let range = current.map_or(pos..pos, |t| t.span.clone());
        let quoted = current.is_some_and(|t| t.key == "id");
        let prefix = if hover {
            current?.name.clone()
        } else {
            sql.get(range.start + usize::from(quoted)..pos)?.to_owned()
        };
        let mut open = vec![];
        for (i, t) in tokens
            .iter()
            .enumerate()
            .take_while(|(_, t)| t.span.start < range.start)
        {
            match t.key.as_str() {
                "(" => open.push(i),
                ")" => {
                    open.pop();
                }
                _ => {}
            }
        }
        let start = open
            .iter()
            .rev()
            .find(|i| matches!(at(&tokens, **i + 1), "SELECT" | "WITH" | "VALUES"))
            .map_or(0, |i| i + 1);
        let depth = if start > 0 {
            tokens[start - 1].depth + 1
        } else {
            0
        };
        let end = (start..tokens.len())
            .find(|&i| tokens[i].depth < depth)
            .unwrap_or(tokens.len());
        // Each arm of a set operation has an independent FROM list.
        let mut start = start;
        let mut end = end;
        for (i, t) in tokens.iter().enumerate().take(end).skip(start) {
            if t.depth == depth && matches!(t.key.as_str(), "UNION" | "INTERSECT" | "EXCEPT") {
                if t.span.end <= range.start {
                    start = i;
                } else {
                    end = i;
                    break;
                }
            }
        }
        let scope = &tokens[start..end];
        let flat: Vec<_> = scope.iter().filter(|t| t.depth == depth).collect();
        let mut ctes = vec![];
        for (i, t) in tokens.iter().enumerate() {
            if t.span.start >= range.start {
                break;
            }
            if matches!(t.key.as_str(), "WITH" | "RECURSIVE" | ",")
                && at(&tokens, i + 2) == "AS"
                && at(&tokens, i + 3) == "("
            {
                let name = tokens[i + 1].name.clone();
                let inner = &tokens[i + 4..];
                let end = inner
                    .iter()
                    .position(|v| v.depth <= t.depth)
                    .unwrap_or(inner.len());
                ctes.push(Binding {
                    alias: name.clone(),
                    table: name,
                    fields: projection(&inner[..end], t.depth + 1),
                    ..Default::default()
                });
            }
        }
        let mut bindings = vec![];
        let mut aliases = vec![];
        let mut in_from = false;
        for (i, t) in flat.iter().enumerate() {
            let key = t.key.as_str();
            if key == "AS"
                && !in_from
                && let Some(a) = flat.get(i + 1)
                && alias(a)
            {
                aliases.push(a.name.clone());
            }
            if matches!(
                key,
                "WHERE" | "PREWHERE" | "GROUP" | "HAVING" | "ORDER" | "LIMIT" | "SET" | "UNION"
            ) {
                in_from = false;
            }
            if !matches!(key, "FROM" | "JOIN" | "UPDATE" | "INTO") && !(in_from && key == ",") {
                continue;
            }
            in_from = true;
            let mut j = i + 1;
            let Some(first) = flat.get(j) else { continue };
            if first.key == "("
                && let Some(close) = flat.get(j + 1)
                && close.key == ")"
            {
                let mut alias_at = j + 2;
                if flat.get(alias_at).is_some_and(|t| t.key == "AS") {
                    alias_at += 1;
                }
                if let Some(name) = flat.get(alias_at).filter(|a| alias(a)) {
                    let left = scope.partition_point(|t| t.span.start < first.span.end);
                    let right = scope.partition_point(|t| t.span.start < close.span.start);
                    bindings.push(Binding {
                        alias: name.name.clone(),
                        table: name.name.clone(),
                        fields: projection(&scope[left..right], depth + 1),
                        ..Default::default()
                    });
                }
                continue;
            }
            if !first.ident() {
                continue;
            }
            let mut b = Binding::default();
            if flat.get(j + 1).is_some_and(|t| t.key == ".") {
                b.schema = Some(first.name.clone());
                j += 2;
            }
            let Some(name) = flat.get(j) else { continue };
            if !name.ident() {
                continue;
            }
            b.table = name.name.clone();
            j += 1;
            if flat.get(j).is_some_and(|t| t.key == "AS") {
                j += 1;
            }
            b.alias = flat
                .get(j)
                .filter(|a| alias(a))
                .map_or_else(|| b.table.clone(), |t| t.name.clone());
            if b.schema.is_none()
                && let Some(cte) = ctes.iter().find(|c| c.table.eq_ignore_ascii_case(&b.table))
            {
                b.fields.clone_from(&cte.fields);
            }
            bindings.push(b);
        }
        let before: Vec<_> = scope
            .iter()
            .take_while(|t| t.span.end <= range.start)
            .cloned()
            .collect();
        let qualifier = if before.last().is_some_and(|t| t.key == ".") {
            before
                .iter()
                .rev()
                .nth(1)
                .filter(|t| t.ident())
                .map(|t| t.name.clone())
        } else {
            None
        };
        let has_paren = sql[range.end..].trim_start().starts_with('(');
        Some(Self {
            prefix,
            range,
            quoted,
            qualifier,
            before,
            bindings,
            ctes,
            aliases,
            nested: open.len() > depth,
            has_paren,
        })
    }
    pub fn key(&self, n: usize) -> &str {
        self.before.iter().rev().nth(n).map_or("", |t| &t.key)
    }
    pub fn clause(&self) -> &str {
        let mut level = 0;
        for t in self.before.iter().rev() {
            let key = t.key.as_str();
            match key {
                ")" => level += 1,
                "(" if level > 0 => level -= 1,
                "SELECT" | "FROM" | "JOIN" | "ON" | "WHERE" | "PREWHERE" | "GROUP" | "ORDER"
                | "HAVING" | "LIMIT" | "OFFSET" | "UNION" | "EXCEPT" | "INTERSECT" | "UPDATE"
                | "SET" | "INTO" | "VALUES" | "RETURNING" | "WINDOW" | "CALL" | "EXEC"
                    if level == 0 =>
                {
                    return key;
                }
                _ => {}
            }
        }
        ""
    }
}
