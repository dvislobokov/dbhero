//! Context-sensitive completions shared by the consoles of one connection.
use super::{Content, Source, Table, Workspace, catalog, db};
use crate::i18n as tr;
use db::symbols::{Columns, Kind, Relation, Symbols};
use gpui_component::input::{Rope, RopeExt};
use lsp_types::{
    CompletionItem, CompletionItemKind as K, CompletionTextEdit, Documentation, TextEdit,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub(crate) mod context;
pub(crate) mod redis;
mod shortcuts;
pub(crate) use shortcuts::init;
mod definition;
mod draft;
pub use definition::Definition;
mod grammar;
mod tools;
pub use draft::{Draft, Problem, Statement};
mod popup;
mod provider;
mod signature;
use context::Query;
#[cfg(test)]
use context::statement;
pub use popup::Completion;
pub use provider::attach;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Dialect {
    #[default]
    Pg,
    Sqlite,
    DuckDb,
    Ms,
    Mysql,
    Maria,
    ClickHouse,
    Cassandra,
    Mongo,
    Redis,
}
use Dialect::*;
impl Dialect {
    pub fn highlight_language(self) -> &'static str {
        match self {
            Self::Mongo => "javascript",
            Self::Redis => "redis",
            _ => "sql",
        }
    }
    pub fn console_label(self) -> &'static str {
        match self {
            Self::Cassandra => "CQL",
            Self::Mongo => "MQL",
            Self::Redis => "Redis",
            _ => "SQL",
        }
    }

    pub fn script_extension(self) -> &'static str {
        match self {
            Self::Cassandra => "cql",
            Self::Mongo => "js",
            Self::Redis => "redis",
            _ => "sql",
        }
    }

    pub fn default_script(self) -> &'static str {
        match self {
            Self::Mongo => "db.getCollectionNames();",
            Self::Redis => "SCAN 0 COUNT 100",
            Self::Cassandra => "SELECT release_version, cluster_name FROM system.local;",
            _ => "SELECT 1;",
        }
    }

    pub fn has_placeholders(self) -> bool {
        !matches!(self, Self::Mongo | Self::Redis)
    }

    pub fn checks_syntax(self) -> bool {
        !matches!(self, Self::Mongo | Self::Redis)
    }

    pub fn can_format(self) -> bool {
        !matches!(self, Self::Mongo | Self::Redis)
    }

    pub fn flat_schema(self) -> bool {
        matches!(
            self,
            Self::Mysql
                | Self::Maria
                | Self::ClickHouse
                | Self::Cassandra
                | Self::Mongo
                | Self::Redis
        )
    }

    pub fn catalog_kinds(self) -> &'static [db::catalog::Category] {
        match self {
            Pg => db::catalog::PG,
            Maria => db::catalog::MARIA,
            Mysql => db::catalog::MYSQL,
            Ms => db::catalog::MS,
            ClickHouse => db::catalog::CLICKHOUSE,
            Cassandra => db::catalog::CASSANDRA,
            Mongo => &[],
            Redis => &[db::catalog::Category::RedisKeys],
            Sqlite => db::catalog::SQLITE,
            DuckDb => db::catalog::DUCKDB,
        }
    }

    pub fn supports_table_design(self) -> bool {
        !matches!(
            self,
            Self::DuckDb | Self::ClickHouse | Self::Cassandra | Self::Mongo | Self::Redis
        )
    }

    pub(crate) fn mysql(self) -> bool {
        matches!(self, Mysql | Maria)
    }
    pub fn label(self) -> &'static str {
        match self {
            Pg => "PostgreSQL",
            Sqlite => "SQLite",
            DuckDb => "DuckDB",
            Ms => "SQL Server",
            Mysql => "MySQL",
            Maria => "MariaDB",
            ClickHouse => "ClickHouse",
            Cassandra => "Cassandra",
            Mongo => "MongoDB",
            Redis => "Redis",
        }
    }
    pub(crate) fn ident(self, name: &str, force: bool) -> String {
        if self == Mongo {
            return serde_json::Value::from(name).to_string();
        }
        let bare = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if !force
            && bare
            && (!matches!(self, Pg | Cassandra) || !name.bytes().any(|c| c.is_ascii_uppercase()))
            && !matches!(
                name.to_ascii_uppercase().as_str(),
                "SELECT"
                    | "FROM"
                    | "JOIN"
                    | "GROUP"
                    | "ORDER"
                    | "WHERE"
                    | "BY"
                    | "TABLE"
                    | "COLUMN"
                    | "USER"
                    | "LIMIT"
                    | "HAVING"
                    | "KEY"
                    | "DATABASE"
                    | "AS"
                    | "WITH"
                    | "NULL"
                    | "PRIMARY"
                    | "INDEX"
                    | "DEFAULT"
                    | "CHECK"
                    | "RETURNING"
                    | "CASE"
                    | "UNION"
                    | "END"
                    | "VALUES"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "IN"
                    | "ON"
                    | "OFFSET"
                    | "INSERT"
                    | "UPDATE"
                    | "DELETE"
                    | "ALL"
                    | "DISTINCT"
                    | "INTO"
                    | "WINDOW"
                    | "TRUE"
                    | "FALSE"
                    | "WHEN"
                    | "ASC"
                    | "DESC"
                    | "IS"
                    | "BETWEEN"
                    | "LIKE"
                    | "REFERENCES"
                    | "CONSTRAINT"
                    | "ALTER"
                    | "CREATE"
                    | "DROP"
            )
        {
            return name.into();
        }
        match self {
            Ms => format!("[{}]", name.replace(']', "]]")),
            Mysql | Maria => format!("`{}`", name.replace('`', "``")),
            ClickHouse => format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`")),
            _ => db::quote(name),
        }
    }
}

#[derive(Default)]
struct Cache {
    symbols: Option<Symbols>,
    scope: Option<String>,
    previous: Option<(Option<String>, Symbols)>,
    columns: HashMap<Relation, Columns>,
    retry: Option<Instant>,
}
impl Cache {
    fn ready(&self) -> bool {
        self.retry
            .is_none_or(|t| t.elapsed() > Duration::from_secs(10))
    }
    fn load(&mut self, source: &Source, schema: Option<&str>) {
        if self.scope.as_deref() != schema {
            let cached = self.previous.take();
            self.previous = self.symbols.take().map(|s| (self.scope.take(), s));
            self.symbols = cached
                .filter(|(scope, _)| scope.as_deref() == schema)
                .map(|(_, s)| s);
            self.scope = schema.map(str::to_owned);
            self.retry = None;
        }
        if self.symbols.is_none() && self.ready() {
            match source.symbols_in(schema) {
                Ok(s) => self.symbols = Some(s),
                Err(_) => self.retry = Some(Instant::now()),
            }
        }
    }
}

pub struct Index {
    source: Source,
    pub native: Dialect,
    schemas: Vec<String>,
    default_path: Vec<String>,
    tables: Vec<(Relation, &'static str)>,
    cache: Mutex<Cache>,
}
impl Index {
    pub(crate) fn relation_names(&self) -> impl Iterator<Item = (&str, &str)> {
        self.tables
            .iter()
            .map(|((schema, name), _)| (schema.as_str(), name.as_str()))
    }

    pub fn new(source: &Source, tables: &[Table], catalog: &catalog::State) -> Arc<Self> {
        Arc::new(Self {
            source: source.clone(),
            native: source.dialect(),
            default_path: catalog.namespace.path.clone(),
            schemas: catalog
                .schemas
                .iter()
                .map(|(name, _)| name.clone())
                .chain(
                    catalog
                        .siblings
                        .iter()
                        .filter(|_| {
                            matches!(source.dialect(), Cassandra | ClickHouse | Mongo | Redis)
                        })
                        .cloned(),
                )
                .collect(),
            tables: tables
                .iter()
                .map(|t| ((t.schema.clone(), t.name.clone()), t.relation))
                .collect(),
            cache: Mutex::default(),
        })
    }
    fn resolve(&self, b: &context::Binding, cache: &Cache) -> Option<Relation> {
        if let Some(schema) = &b.schema {
            return self
                .tables
                .iter()
                .map(|t| &t.0)
                .find(|(s, t)| s.eq_ignore_ascii_case(schema) && t.eq_ignore_ascii_case(&b.table))
                .cloned();
        }
        // A metadata timeout must not redirect an unqualified reference to a different namespace.
        let path_rank = |name: &str| {
            if let Some(symbols) = &cache.symbols {
                return symbols.path.iter().position(|s| s == name);
            }
            if let Some(ref scope) = cache.scope {
                return match name {
                    "pg_catalog" if self.native == Pg => Some(0),
                    ns if ns == scope => Some(1),
                    _ => None,
                };
            }
            self.default_path.iter().position(|s| s == name)
        };
        self.tables
            .iter()
            .map(|t| &t.0)
            .filter(|(_, name)| name.eq_ignore_ascii_case(&b.table))
            .filter_map(|r| path_rank(&r.0).map(|pos| (pos, r)))
            .min_by_key(|(pos, _)| *pos)
            .map(|(_, r)| r.clone())
    }
    fn columns(&self, q: &Query, out: &mut Suggestions, cache: &mut Cache, live: bool) {
        let qualifier = q.qualifier.as_ref();
        let mut sources = vec![];
        for b in q.bindings.iter().take(32) {
            if qualifier.is_some_and(|s| !b.alias.eq_ignore_ascii_case(s)) {
                continue;
            }
            if qualifier.is_none() && b.alias != b.table {
                out.name(&b.alias, K::VARIABLE, &b.table);
            }
            if !b.fields.is_empty()
                || q.ctes
                    .iter()
                    .any(|c| c.table.eq_ignore_ascii_case(&b.table))
            {
                for name in &b.fields {
                    out.name(name, K::FIELD, &b.alias);
                }
            } else if live && let Some(key) = self.resolve(b, cache) {
                sources.push((key, b.alias.clone()));
            }
        }
        if let Some(qual) = qualifier
            && sources.is_empty()
            && live
            && !q
                .bindings
                .iter()
                .any(|b| b.alias.eq_ignore_ascii_case(qual))
        {
            let schema = if q.key(2) == "." {
                q.before.iter().rev().nth(3).map(|t| t.name.clone())
            } else {
                None
            };
            if let Some(key) = self.resolve(
                &context::Binding {
                    schema,
                    table: qual.clone(),
                    ..Default::default()
                },
                cache,
            ) {
                sources.push((key, qual.clone()));
            }
        }
        let missing: Vec<_> = sources
            .iter()
            .map(|(r, _)| r)
            .filter(|r| !cache.columns.contains_key(*r))
            .cloned()
            .collect();
        if !missing.is_empty() && cache.ready() {
            if cache.columns.len() + missing.len() > 128 {
                cache
                    .columns
                    .retain(|key, _| sources.iter().any(|(r, _)| r == key));
            }
            match self.source.editor_columns(&missing) {
                Ok(cols) => cache.columns.extend(missing.into_iter().zip(cols)),
                Err(_) => cache.retry = Some(Instant::now()),
            }
        }
        for (key, alias) in &sources {
            if let Some(columns) = cache.columns.get(key) {
                for (name, ty) in columns {
                    if !out.accepts(name) {
                        continue;
                    }
                    let mut insert = out.d.ident(name, q.quoted);
                    if qualifier.is_none() && sources.len() > 1 {
                        insert = format!("{}.{}", out.d.ident(alias, false), insert);
                    }
                    out.add(name, insert, K::FIELD, &format!("{alias} · {ty}"), None);
                }
            }
        }
    }
    #[cfg(test)]
    fn suggest(&self, q: &Query, d: Dialect) -> Vec<Choice> {
        self.suggest_in(q, d, None)
    }
    fn suggest_in(&self, q: &Query, d: Dialect, scope: Option<&str>) -> Vec<Choice> {
        let mut out = Suggestions::new(q, d);
        if d == Redis {
            redis::suggest(q, self, scope, &mut out);
            return out.items;
        }
        if d == Mongo {
            if q.key(0) == "USE" {
                for name in &self.schemas {
                    out.name(name, K::MODULE, tr::database());
                }
                return out.items;
            }
            out.mongo(q);
            if self.native == Mongo {
                self.mongo_names(q, scope, &mut out);
            }
            return out.items;
        }
        let live = d == self.native;
        if live
            && matches!(d, Cassandra | ClickHouse)
            && (q.key(0) == "USE"
                || d == Cassandra && q.key(0) == "KEYSPACE" && q.key(1) != "CREATE")
        {
            for name in &self.schemas {
                out.name(
                    name,
                    K::MODULE,
                    if d == Cassandra {
                        tr::cql_keyspace()
                    } else {
                        tr::database()
                    },
                );
                if out.full() {
                    break;
                }
            }
            return out.items;
        }
        let mode = out.syntax(q);
        let qual = q.qualifier.as_deref();
        let schema = qual.is_some_and(|s| {
            (live && self.schemas.iter().any(|n| n.eq_ignore_ascii_case(s))
                || d == Pg && s.eq_ignore_ascii_case("pg_catalog"))
                && (mode == Mode::Table
                    || !q.bindings.iter().any(|b| b.alias.eq_ignore_ascii_case(s)))
        });
        if mode == Mode::Only {
            return out.items;
        }
        if live
            && qual.is_none()
            && matches!(
                mode,
                Mode::Table | Mode::Expr | Mode::Type | Mode::Procedure
            )
        {
            for name in &self.schemas {
                out.name(
                    name,
                    K::MODULE,
                    match d {
                        Cassandra => tr::cql_keyspace(),
                        ClickHouse => tr::database(),
                        _ => tr::schema(),
                    },
                );
            }
        }
        if mode == Mode::Table || schema && mode == Mode::Expr {
            if qual.is_none() {
                for c in &q.ctes {
                    out.name(&c.table, K::CLASS, "CTE");
                }
            }
            if live {
                let preferred = scope.filter(|_| qual.is_none());
                let (local, other) = (
                    self.tables
                        .iter()
                        .filter(|((ns, _), _)| preferred == Some(ns.as_str())),
                    self.tables
                        .iter()
                        .filter(|((ns, _), _)| preferred != Some(ns.as_str())),
                );
                for ((ns, table), kind) in local.chain(other) {
                    if qual.is_some_and(|s| !s.eq_ignore_ascii_case(ns)) || !out.accepts(table) {
                        continue;
                    }
                    let mut insert = d.ident(table, q.quoted);
                    // A console can issue USE while the explorer remains
                    // on its original database. Keep such completions explicit.
                    let elsewhere =
                        matches!(d, Cassandra | ClickHouse) && scope.is_some_and(|s| s != ns);
                    if qual.is_none() && (matches!(d, Pg | Ms) || elsewhere) {
                        insert = format!("{}.{}", d.ident(ns, false), insert);
                    }
                    out.add(
                        table,
                        insert,
                        K::CLASS,
                        &format!("{ns} · {}", crate::db::label(kind)),
                        None,
                    );
                    if out.full() {
                        break;
                    }
                }
            }
        }
        let from_function = mode == Mode::Table
            && d == Pg
            && !q.prefix.is_empty()
            && matches!(q.clause(), "FROM" | "JOIN");
        if mode == Mode::Table && !matches!(d, Sqlite | DuckDb) && !from_function {
            return out.items;
        }
        let clause = q.clause();
        if mode == Mode::Expr
            && qual.is_none()
            && (clause == "ORDER"
                || clause == "GROUP" && d != Ms
                || clause == "HAVING" && (d.mysql() || d == Sqlite))
        {
            for a in &q.aliases {
                out.name(a, K::VARIABLE, "SELECT");
            }
        }
        let mut offline = Cache::default();
        let mut shared = live.then(|| self.cache.lock().unwrap_or_else(|e| e.into_inner()));
        let cache = shared.as_deref_mut().unwrap_or(&mut offline);
        if live {
            cache.load(&self.source, scope);
        }
        if mode == Mode::Expr && !schema {
            self.columns(q, &mut out, cache, live);
            if qual.is_some() {
                return out.items;
            }
        }
        if qual.is_none() {
            out.builtins(if from_function { Mode::Expr } else { mode }, q);
        }
        let pg_functions =
            d == Pg && (mode == Mode::Expr || from_function || mode == Mode::Procedure);
        if pg_functions
            && mode != Mode::Procedure
            && cache.symbols.is_none()
            && qual.is_none_or(|s| s.eq_ignore_ascii_case("pg_catalog"))
        {
            out.pg_fallback(q);
        }
        if live && let Some(symbols) = &cache.symbols {
            // Rank before applying the UI limit. A short prefix such as pg_ matches hundreds of routines.
            let ranked_lookup = pg_functions && !q.prefix.is_empty();
            let iter: Box<dyn Iterator<Item = &db::symbols::Symbol> + '_> = if ranked_lookup {
                let mut ranked = symbols
                    .items
                    .iter()
                    .filter_map(|sym| {
                        if qual.is_some_and(|s| !sym.schema.eq_ignore_ascii_case(s)) {
                            return None;
                        }
                        let rank = out.routine_rank(&sym.name)?;
                        Some(((rank, !sym.visible), sym))
                    })
                    .collect::<Vec<_>>();
                ranked.sort_by_key(|(score, _)| *score);
                Box::new(ranked.into_iter().map(|(_, sym)| sym))
            } else {
                Box::new(symbols.items.iter())
            };
            for sym in iter {
                if out.full() {
                    break;
                }
                if !ranked_lookup
                    && (qual.is_some_and(|s| !sym.schema.eq_ignore_ascii_case(s))
                        || !out.accepts(&sym.name))
                {
                    continue;
                }
                let (want, kind) = match sym.kind {
                    Kind::Procedure => (Mode::Procedure, K::METHOD),
                    Kind::Type => (Mode::Type, K::TYPE_PARAMETER),
                    Kind::Collation => (Mode::Collation, K::VALUE),
                    Kind::Module => (Mode::Table, K::MODULE),
                    _ => (Mode::Expr, K::FUNCTION),
                };
                if sym.kind == Kind::Window && d == Pg && !matches!(clause, "SELECT" | "ORDER") {
                    continue;
                }
                if sym.kind == Kind::Aggregate
                    && matches!(clause, "WHERE" | "PREWHERE" | "GROUP" | "ON")
                {
                    continue;
                }
                if want != mode && !(from_function && sym.kind == Kind::Function) {
                    continue;
                }
                let mut insert = d.ident(&sym.name, q.quoted);
                if qual.is_none() && !sym.visible {
                    insert = format!("{}.{}", d.ident(&sym.schema, false), insert);
                }
                let callable = matches!(want, Mode::Procedure | Mode::Expr);
                let mut doc = None;
                let detail = if callable {
                    if !q.has_paren {
                        insert.push_str(if sym.signature.is_empty() { "()" } else { "(" });
                    }
                    let mut signature = format!("{}({}) {}", sym.name, sym.signature, sym.result);
                    if !sym.description.is_empty() {
                        signature.push_str(&format!("\n{}", sym.description));
                    }
                    doc = Some(signature);
                    if sym.schema.is_empty() {
                        format!("({})", sym.signature)
                    } else {
                        format!("{} · {}", sym.schema, sym.result)
                    }
                } else {
                    format!("{} {}", sym.schema, sym.result)
                };
                out.add(&sym.name, insert, kind, detail.trim(), doc);
            }
        }
        out.items
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Only,
    Expr,
    Table,
    Type,
    Procedure,
    Collation,
}
struct Choice {
    name: String,
    insert: String,
    detail: String,
    kind: K,
    docs: Vec<String>,
}
impl Choice {
    fn item(self, range: lsp_types::Range, prefix: &str) -> CompletionItem {
        let highlight = self
            .name
            .get(..prefix.len())
            .filter(|s| s.eq_ignore_ascii_case(prefix))
            .unwrap_or_default()
            .to_owned();
        CompletionItem {
            label: self.name,
            kind: Some(self.kind),
            detail: Some(self.detail),
            documentation: (!self.docs.is_empty())
                .then(|| Documentation::String(self.docs.join("\n"))),
            filter_text: Some(highlight),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range,
                new_text: self.insert,
            })),
            ..Default::default()
        }
    }
}
struct Suggestions {
    d: Dialect,
    prefix: String,
    compact: String,
    quoted: bool,
    items: Vec<Choice>,
    seen: HashMap<String, usize>,
}
impl Suggestions {
    fn new(q: &Query, d: Dialect) -> Self {
        Self {
            d,
            prefix: q.prefix.to_lowercase(),
            compact: q.prefix.replace('_', "").to_ascii_lowercase(),
            quoted: q.quoted,
            items: vec![],
            seen: HashMap::new(),
        }
    }
    fn full(&self) -> bool {
        self.items.len() >= 100
    }
    fn accepts(&self, name: &str) -> bool {
        !self.full()
            && (self.prefix.is_empty()
                || name
                    .get(..self.prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(&self.prefix))
                || !name.is_ascii() && name.to_lowercase().starts_with(&self.prefix))
    }
    fn routine_rank(&self, name: &str) -> Option<u8> {
        if name.eq_ignore_ascii_case(&self.prefix) {
            return Some(0);
        }
        let literal = self.accepts(name);
        if self.quoted || self.d != Pg || self.compact.len() < 2 || !self.compact.is_ascii() {
            return literal.then_some(3);
        }
        let mut bytes = name.bytes().filter(|b| *b != b'_');
        for ch in self.compact.bytes() {
            if bytes.next()?.to_ascii_lowercase() != ch {
                return None;
            }
        }
        if bytes.next().is_none() {
            return Some(1);
        }
        if PG_ROUTINES.iter().any(|(n, _)| *n == name) {
            return Some(2);
        }
        Some(if literal { 3 } else { 4 })
    }
    fn pg_fallback(&mut self, q: &Query) {
        for &(name, args) in PG_ROUTINES {
            let suffix = if q.has_paren { "" } else { "(" };
            self.add(
                name,
                format!("{name}{suffix}"),
                K::FUNCTION,
                "PostgreSQL",
                Some(format!("{name}({args})")),
            );
        }
    }
    fn add(&mut self, name: &str, insert: String, kind: K, detail: &str, doc: Option<String>) {
        if self.full()
            || !self.accepts(name)
                && !(matches!(kind, K::FUNCTION | K::METHOD) && self.routine_rank(name).is_some())
        {
            return;
        }
        let key = if kind == K::FUNCTION && !insert.contains('"') {
            insert.to_ascii_lowercase()
        } else {
            insert.clone()
        };
        if let Some(&i) = self.seen.get(&key) {
            if let Some(doc) = doc
                && self.items[i].docs.len() < 6
                && !self.items[i].docs.contains(&doc)
            {
                self.items[i].docs.push(doc);
            }
            return;
        }
        self.seen.insert(key, self.items.len());
        self.items.push(Choice {
            name: name.into(),
            insert,
            detail: detail.into(),
            kind,
            docs: doc.into_iter().collect(),
        });
    }
    fn name(&mut self, name: &str, k: K, detail: &str) {
        if self.accepts(name) {
            self.add(name, self.d.ident(name, self.quoted), k, detail, None);
        }
    }
}

// Available when fetching PostgreSQL routine metadata fails.
const PG_ROUTINES: &[(&str, &str)] = &[
    ("pg_table_size", "regclass"),
    ("pg_total_relation_size", "regclass"),
    ("pg_relation_size", "regclass [, text]"),
    ("pg_indexes_size", "regclass"),
    ("pg_database_size", "name | oid"),
    ("pg_tablespace_size", "name | oid"),
    ("pg_column_size", "any"),
    ("pg_size_pretty", "bigint | numeric"),
    ("pg_size_bytes", "text"),
    ("pg_typeof", "any"),
    ("pg_get_viewdef", "regclass"),
    ("pg_get_indexdef", "regclass"),
];

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::verify_scopes;
