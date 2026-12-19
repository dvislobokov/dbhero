use crate::i18n as tr;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{
    Connection, OpenFlags,
    hooks::{AuthAction, AuthContext, Authorization},
    types::ValueRef,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

pub mod access;
pub mod alter;
pub mod browse;
pub mod catalog;
pub mod console;
pub mod create;
pub mod drivers;
pub mod duck;
pub mod edit;
mod execution;
pub mod pg;
pub mod search;
pub mod server;
mod sql;
pub use execution::{Cancel, Namespace, Read};
pub mod diagram;
pub mod stats;
pub mod symbols;
pub(crate) mod tls;
#[derive(Default)]
pub struct Catalog {
    pub monitoring: stats::Access,
    pub tables: Vec<Table>,
    pub schemas: Vec<String>,
    pub namespace: Namespace,
    /// Connectable sibling databases. Their objects are only read on expansion.
    pub siblings: Vec<String>,
}

/// Only attach this context to a metadata error after the server confirmed
/// the connected database. Login and transport failures still prevent opening.
#[derive(Debug)]
pub(crate) struct CatalogUnavailable(pub Namespace);

impl std::fmt::Display for CatalogUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr::catalog_unavailable())
    }
}

pub const SAMPLE: &str = "SELECT id, name, email, city, orders\nFROM customers\nWHERE orders > 0\nORDER BY orders DESC\nLIMIT 100;";
pub const LIMIT: usize = 200;
pub const PAGE_SIZES: [usize; 5] = [50, 100, LIMIT, 500, 1000];

#[derive(Clone)]
pub enum Source {
    Demo(std::sync::Arc<Demo>),
    File(PathBuf),
    /// An embedded DuckDB database file. The engine is linked into the executable.
    DuckDb(PathBuf),
    Postgres(std::sync::Arc<pg::Profile>),
    Server(std::sync::Arc<server::Profile>),
    Driver(std::sync::Arc<drivers::Profile>),
}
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

    fn binary(bytes: &[u8]) -> Self {
        use std::fmt::Write;
        let mut hex = String::with_capacity(2 + bytes.len() * 2);
        hex.push_str("0x");
        for byte in bytes {
            let _ = write!(hex, "{byte:02x}");
        }
        Self::new(hex, Kind::Binary)
    }
    pub(crate) fn null() -> Self {
        Self::new("NULL", Kind::Null)
    }
    pub(crate) fn new(text: impl Into<String>, kind: Kind) -> Self {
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
#[cfg(test)]
impl PartialEq<&str> for Cell {
    fn eq(&self, rhs: &&str) -> bool {
        self.text == *rhs
    }
}

/// Optional display metadata supplied by the driver. Text and parameter values
/// remain in their exact wire representation, even while the user edits them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Temporal {
    Date,
    Time,
    TimeWithZone,
    Timestamp,
    TimestampWithZone,
}

pub trait RowSink {
    fn affected(&mut self, _n: u64) {}
    fn temporal_columns(&mut self, _types: Vec<Option<Temporal>>) {}
    fn columns(&mut self, names: Vec<String>) -> Result<()>;
    fn row(&mut self, cells: Vec<Cell>) -> Result<()>;
}

#[derive(Default, Debug, Clone)]
pub struct Grid {
    /// Zero-based result number, including earlier results already discarded.
    pub(crate) result_index: usize,
    pub columns: Vec<String>,
    pub rows: Vec<std::sync::Arc<Vec<Cell>>>,
    pub truncated: bool,
    pub request: Read,
    temporal: Vec<Option<Temporal>>,
    limit: usize,
}
impl Grid {
    pub fn temporal(&self, column: usize) -> Option<Temporal> {
        self.temporal.get(column).copied().flatten()
    }
}
impl RowSink for Grid {
    fn temporal_columns(&mut self, types: Vec<Option<Temporal>>) {
        self.temporal = types;
    }
    fn columns(&mut self, names: Vec<String>) -> Result<()> {
        self.columns = names;
        Ok(())
    }
    fn row(&mut self, cells: Vec<Cell>) -> Result<()> {
        if self.limit == 0 || self.rows.len() < self.limit {
            self.rows.push(std::sync::Arc::new(cells));
        } else {
            self.truncated = true;
        }
        Ok(())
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
    pub fields: Vec<edit::Field>,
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
    fn link(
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
    fn link_groups(&mut self) {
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
    fn add(&mut self, title: &'static str, name: String, detail: String) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.title == title) {
            g.items.push((name, detail))
        } else {
            self.groups.push(Group {
                title,
                items: vec![(name, detail)],
            })
        }
    }
    #[cfg(test)]
    pub fn sql(&self) -> String {
        format!(
            "SELECT * FROM {}.{};",
            quote(&self.schema),
            quote(&self.name)
        )
    }
}
pub fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

// Each demo session owns a shared in-memory database. Its anchor keeps the data alive
// between operations. Readers still have independent, read-only connections.
pub struct Demo {
    uri: String,
    anchor: std::sync::Mutex<Option<Connection>>,
}
impl Demo {
    fn open(&self) -> Result<Connection> {
        let open = || {
            Connection::open_with_flags(
                &self.uri,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_URI
                    | OpenFlags::SQLITE_OPEN_SHARED_CACHE,
            )
        };
        let mut anchor = self.anchor.lock().unwrap();
        if anchor.is_none() {
            let conn = open()?;
            conn.execute_batch(include_str!("demo.sql"))?;
            *anchor = Some(conn);
        }
        Ok(open()?)
    }
}

impl Source {
    pub fn remote(&self) -> bool {
        matches!(self, Self::Postgres(_) | Self::Server(_) | Self::Driver(_))
    }
    pub fn in_database(&self, database: &str) -> Result<Self> {
        ensure!(
            !database.is_empty() && !database.contains('\0'),
            tr::required_fields()
        );
        match self {
            Self::Postgres(p) => Ok(p.in_database(database)),
            Self::Server(p) => p.in_database(database),
            Self::Driver(p) => p.in_database(database),
            _ => bail!(tr::no_schema_change()),
        }
    }
    pub fn demo() -> Self {
        Self::Demo(std::sync::Arc::new(Demo {
            uri: format!(
                "file:dbhero-{}?mode=memory&cache=shared",
                uuid::Uuid::new_v4()
            ),
            anchor: std::sync::Mutex::new(None),
        }))
    }
    pub fn driver(&self) -> usize {
        match self {
            Self::Demo(_) | Self::File(_) => 1,
            Self::DuckDb(_) => 10,
            Self::Postgres(_) => 2,
            Self::Server(p) => p.engine.id(),
            Self::Driver(p) => p.engine.id(),
        }
    }
    pub fn dialect(&self) -> crate::editor::Dialect {
        use crate::editor::Dialect::*;
        match self {
            Self::Demo(_) | Self::File(_) => Sqlite,
            Self::DuckDb(_) => DuckDb,
            Self::Postgres(_) => Pg,
            Self::Server(p) => p.engine.dialect(),
            Self::Driver(p) => p.engine.dialect(),
        }
    }
    pub fn ident(&self, name: &str) -> String {
        self.dialect().ident(name, true)
    }
    pub fn table_name(&self, schema: &str, name: &str) -> String {
        if self.dialect() == crate::editor::Dialect::Mongo {
            return format!(
                "db.getSiblingDB({}).getCollection({})",
                serde_json::Value::from(schema),
                serde_json::Value::from(name)
            );
        }
        format!("{}.{}", self.ident(schema), self.ident(name))
    }
    pub fn select(&self, table: &Table) -> String {
        if self.dialect() == crate::editor::Dialect::Mongo {
            return format!(
                "{}.find({{}}).limit({LIMIT});",
                self.table_name(&table.schema, &table.name)
            );
        }
        if matches!(
            self.dialect(),
            crate::editor::Dialect::ClickHouse | crate::editor::Dialect::Cassandra
        ) {
            return format!(
                "SELECT * FROM {}\nLIMIT {LIMIT};",
                self.table_name(&table.schema, &table.name)
            );
        }
        format!(
            "SELECT * FROM {};",
            self.table_name(&table.schema, &table.name)
        )
    }
    pub fn endpoint(&self) -> String {
        match self {
            Self::Demo(_) => ":memory:".into(),
            Self::File(p) | Self::DuckDb(p) => p.display().to_string(),
            Self::Postgres(p) => p.endpoint(),
            Self::Server(p) => p.endpoint(),
            Self::Driver(p) => p.endpoint(),
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::Demo(_) => "shop_demo".into(),
            Self::File(path) | Self::DuckDb(path) => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            Self::Postgres(profile) => profile.name().to_owned(),
            Self::Server(p) => p.options.database.clone(),
            Self::Driver(p) => p.options.database.clone(),
        }
    }
    pub fn pg(&self) -> bool {
        matches!(self, Self::Postgres(_))
    }

    // Never recreate a database that was moved or deleted after it was opened.
    fn sqlite_for_write(&self) -> Result<Connection> {
        let conn = match self {
            Self::Demo(demo) => demo.open()?,
            Self::File(path) => {
                Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
                    .context(tr::open_sqlite())?
            }
            _ => bail!(tr::expect_sqlite()),
        };
        ensure!(!conn.is_readonly("main")?, tr::sqlite_read_only());
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
        Ok(conn)
    }

    fn sqlite(&self) -> Result<Connection> {
        let db = match self {
            Self::Demo(demo) => demo.open()?,
            Self::File(path) => Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .context(tr::open_sqlite())?,
            _ => bail!(tr::expect_sqlite()),
        };
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
        let start = Instant::now();
        db.progress_handler(1000, Some(move || start.elapsed() > Duration::from_secs(5)));
        Ok(db)
    }
    pub fn catalog(&self) -> Result<Catalog> {
        self.catalog_cancel(&Cancel::default())
    }
    pub fn catalog_cancel(&self, cancel: &Cancel) -> Result<Catalog> {
        cancel.check()?;
        crate::logging::operation(
            self,
            "catalog",
            || {
                if self.pg() {
                    return pg::catalog(self, cancel);
                }
                if let Self::Server(p) = self {
                    return p.catalog(cancel);
                }
                if let Self::Driver(p) = self {
                    return p.connect()?.catalog(cancel);
                }
                if let Self::DuckDb(path) = self {
                    return duck::catalog(self, path, cancel);
                }
                let db = self.sqlite()?;
                let _guard = cancel.sqlite(&db)?;
                let mut list=db.prepare("SELECT name,type='view' FROM sqlite_schema WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*' ORDER BY type,name")?;
                let tables = list
                    .query_map([], |r| {
                        let view = r.get(1)?;
                        Ok(Table {
                            schema: "main".into(),
                            name: r.get(0)?,
                            view,
                            relation: if view { "Views" } else { "Tables" },
                            ..Default::default()
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(Catalog {
                    tables,
                    schemas: vec!["main".into()],
                    namespace: Namespace::fixed(self.label(), "main".into()),
                    ..Default::default()
                })
            },
            |v| v.tables.len(),
        )
    }
    pub fn describe(&self, schema: &str, name: &str) -> Result<Table> {
        self.describe_cancel(schema, name, &Cancel::default())
    }
    pub fn describe_cancel(&self, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
        cancel.check()?;
        crate::logging::operation(
            self,
            "describe",
            || {
                if self.pg() {
                    return pg::describe(self, schema, name, cancel);
                }
                if let Self::Server(p) = self {
                    return p.describe(schema, name, cancel);
                }
                if let Self::Driver(p) = self {
                    return p.connect()?.describe(schema, name, cancel);
                }
                if let Self::DuckDb(path) = self {
                    return duck::describe(path, schema, name, cancel);
                }
                ensure!(schema == "main", tr::no_schema_change());
                let db = self.sqlite()?;
                let _guard = cancel.sqlite(&db)?;
                let (ddl,view):(String,bool)=db.query_row("SELECT sql,type='view' FROM sqlite_schema WHERE name=?1 AND type IN ('table','view')",[name],|r|Ok((r.get(0)?,r.get(1)?)))?;
                let mut t = Table {
                    schema: schema.into(),
                    name: name.into(),
                    transactional: !view
                        && !ddl
                            .trim_start()
                            .to_ascii_uppercase()
                            .starts_with("CREATE VIRTUAL"),
                    ddl,
                    view,
                    loaded: true,
                    relation: if view { "Views" } else { "Tables" },
                    ..Default::default()
                };
                let mut cols = db.prepare(
                    "SELECT name,type,pk,\"notnull\",hidden,dflt_value IS NOT NULL FROM pragma_table_xinfo(?1) ORDER BY cid",
                )?;
                let mut rows = cols.query([&t.name])?;
                let mut keys = vec![];
                while let Some(r) = rows.next()? {
                    let name: String = r.get(0)?;
                    let pk: i32 = r.get(2)?;
                    if pk > 0 {
                        keys.push((pk, name.clone()))
                    }
                    let ty: String = r.get(1)?;
                    let suffix = if pk > 0 {
                        " · PK"
                    } else if r.get::<_, bool>(3)? {
                        " NOT NULL"
                    } else {
                        ""
                    };
                    t.fields.push(edit::Field {
                        name: name.clone(),
                        editor: edit::Editor::declared(&ty),
                        ty: ty.clone(),
                        nullable: pk == 0 && !r.get::<_, bool>(3)?,
                        generated: r.get::<_, i32>(4)? != 0,
                        defaulted: r.get(5)?,
                    });
                    t.add(COL, name, format!("{ty}{suffix}"))
                }
                keys.sort();
                if keys.len() == 1 && !t.ddl.to_ascii_uppercase().contains("WITHOUT ROWID") {
                    for field in &mut t.fields {
                        if field.name == keys[0].1 && field.ty.eq_ignore_ascii_case("INTEGER") {
                            field.defaulted = true;
                        }
                    }
                }
                t.primary = keys.iter().map(|(_, n)| n.clone()).collect();
                if !keys.is_empty() {
                    t.add(
                        KEY,
                        "PRIMARY KEY".into(),
                        keys.into_iter()
                            .map(|(_, n)| n)
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                }
                let mut idx=db.prepare("SELECT name,\"unique\",origin,(SELECT group_concat(coalesce(i.name,'…'),', ') FROM pragma_index_info(l.name) i), (SELECT sql FROM sqlite_schema WHERE name=l.name) FROM pragma_index_list(?1) l")?;
                let mut rows = idx.query([&t.name])?;
                while let Some(r) = rows.next()? {
                    let cols: String = r.get(3)?;
                    if r.get::<_, String>(2)? == "u" {
                        t.add(KEY, "UNIQUE".into(), cols.clone())
                    }
                    let tag = if r.get::<_, bool>(1)? { "UNIQUE " } else { "" };
                    t.add(IDX, r.get(0)?, format!("{tag}({cols})"));
                    if let Some(sql) = r.get::<_, Option<String>>(4)? {
                        t.ddl.push_str(&format!(";\n\n{sql}"))
                    }
                }
                // An omitted target column refers to the target PK in key order.
                let mut links=db.prepare(r#"WITH links AS (
                    SELECT 0 incoming, ?1 src, f.id, f.seq, f."from" local, f."table" dst, f."to" target
                    FROM pragma_foreign_key_list(?1) f
                    UNION ALL
                    SELECT 1, s.name, f.id, f.seq, f."from", f."table", f."to"
                    FROM sqlite_schema s JOIN pragma_foreign_key_list(s.name) f
                    WHERE s.type='table' AND instr(lower(s.sql),'references')>0 AND f."table"=?1 COLLATE NOCASE
                )
                SELECT incoming,src,id,local,dst,coalesce(target,
                    (SELECT name FROM pragma_table_info(links.dst) WHERE pk=links.seq+1))
                FROM links ORDER BY incoming,src,id,seq"#)?;
                let mut rows = links.query([name])?;
                while let Some(row) = rows.next()? {
                    let incoming: bool = row.get(0)?;
                    let from: String = row.get(1)?;
                    let key = format!("{} · FK {}", from, row.get::<_, usize>(2)? + 1);
                    let local: String = row.get(3)?;
                    let dest: String = row.get(4)?;
                    let Some(remote) = row.get::<_, Option<String>>(5)? else {
                        continue;
                    };
                    if incoming {
                        t.link(&key, true, schema, &from, &remote, &local);
                    } else {
                        t.link(&key, false, schema, &dest, &local, &remote);
                    }
                }
                t.link_groups();
                let mut triggers = db.prepare(
                    "SELECT name,sql FROM sqlite_schema WHERE type='trigger' AND tbl_name=?1",
                )?;
                let mut rows = triggers.query([&t.name])?;
                while let Some(r) = rows.next()? {
                    let sql: String = r.get(1)?;
                    t.ddl.push_str(&format!(";\n\n{sql}"));
                    t.add(TRIGGER, r.get(0)?, sql)
                }

                t.ddl.push(';');
                Ok(t)
            },
            |v| v.groups.len(),
        )
    }
    fn sqlite_scan(
        &self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace> {
        let namespace = Namespace::fixed(self.label(), "main".into());
        namespace.check(read)?;
        let paged = preview && read.browse.is_some();
        let page_sql;
        let sql = if paged {
            page_sql = format!(
                "{} LIMIT {} OFFSET {}",
                read.text(),
                read.limit + 1,
                read.offset
            );
            &page_sql
        } else {
            &read.sql
        };
        let db = self.sqlite()?;
        let handle = db.get_interrupt_handle();
        let _registration = cancel.register(move || handle.interrupt())?;
        // Reset the SQLite watchdog on progress, so a long export can keep streaming.
        let last_row = std::sync::Arc::new(std::sync::Mutex::new(Instant::now()));
        let timer = last_row.clone();
        let stop = cancel.clone();
        db.progress_handler(
            1000,
            Some(move || {
                stop.requested() || timer.lock().unwrap().elapsed() > Duration::from_secs(5)
            }),
        );
        db.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, 1024 * 1024)?;
        db.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_COLUMN, 256)?;
        db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Read { .. }
            | AuthAction::Select
            | AuthAction::Function { .. }
            | AuthAction::Recursive => Authorization::Allow,
            _ => Authorization::Deny,
        }));
        let mut stmt = db.prepare(sql)?;
        ensure!(
            stmt.readonly() && stmt.column_count() > 0,
            tr::one_statement()
        );
        let count = stmt.column_count();
        sink.columns(stmt.column_names().into_iter().map(String::from).collect())?;
        let mut cursor = stmt.query([])?;
        let mut seen = if paged { read.offset } else { 0 };
        while let Some(row) = cursor.next()? {
            if preview && seen < read.offset {
                seen += 1;
                continue;
            }
            sink.row(sqlite_cells(row, count)?)?;
            seen += 1;
            if preview && seen > read.offset + read.limit {
                break;
            }
            *last_row.lock().unwrap() = Instant::now();
        }
        Ok(namespace)
    }
}
fn sqlite_cells(row: &rusqlite::Row<'_>, count: usize) -> Result<Vec<Cell>> {
    (0..count)
        .map(|i| {
            Ok(match row.get_ref(i)? {
                ValueRef::Null => Cell::null(),
                ValueRef::Integer(n) => Cell::new(n.to_string(), Kind::Number),
                ValueRef::Real(n) => Cell::new(n.to_string(), Kind::Number),
                ValueRef::Text(s) => Cell::new(String::from_utf8_lossy(s), Kind::Text),
                ValueRef::Blob(b) => Cell::binary(b),
            })
        })
        .collect()
}
#[cfg(test)]
mod lab;
#[cfg(test)]
mod tests;

// Catalog keys stay stable while the interface language changes.
pub fn label(key: &str) -> &str {
    match key {
        "Columns" => tr::columns(),
        "Keys" => tr::keys(),
        "Indexes" => tr::indexes(),
        "Foreign keys" => tr::foreign_keys(),
        "Incoming references" => tr::references(),
        "Constraints" => tr::constraints(),
        "Triggers" => tr::triggers(),
        "Views" => tr::views(),
        "Tables" => tr::tables(),
        "Collections" => tr::mongo_collections(),
        "Materialized views" => tr::materialized_views(),
        "Foreign tables" => tr::foreign_tables(),
        "Partitioned tables" => tr::partitioned_tables(),
        _ => key,
    }
}
