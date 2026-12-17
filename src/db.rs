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

pub mod catalog;
pub mod pg;
pub mod symbols;
#[derive(Default)]
pub struct Catalog {
    pub tables: Vec<Table>,
    pub schemas: Vec<String>,
}
pub const SAMPLE: &str = "SELECT id, name, email, city, orders\nFROM customers\nWHERE orders > 0\nORDER BY orders DESC\nLIMIT 100;";
const LIMIT: usize = 200;

#[derive(Clone)]
pub enum Source {
    Demo,
    File(PathBuf),
    Postgres(std::sync::Arc<pg::Profile>),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Null,
    Number,
    Bool,
    Text,
}

#[derive(Debug)]
pub struct Cell {
    pub text: String,
    pub kind: Kind,
}
impl Cell {
    fn new(text: impl Into<String>, kind: Kind) -> Self {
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

pub trait RowSink {
    fn columns(&mut self, names: Vec<String>) -> Result<()>;
    fn row(&mut self, cells: Vec<Cell>) -> Result<()>;
}

#[derive(Default, Debug)]
pub struct Grid {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub truncated: bool,
}
impl RowSink for Grid {
    fn columns(&mut self, names: Vec<String>) -> Result<()> {
        self.columns = names;
        Ok(())
    }
    fn row(&mut self, cells: Vec<Cell>) -> Result<()> {
        if self.rows.len() < LIMIT {
            self.rows.push(cells);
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

impl Source {
    pub fn label(&self) -> String {
        match self {
            Self::Demo => "shop_demo".into(),
            Self::File(path) => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            Self::Postgres(profile) => profile.name().to_owned(),
        }
    }
    pub fn pg(&self) -> bool {
        matches!(self, Self::Postgres(_))
    }
    fn sqlite(&self) -> Result<Connection> {
        let db = match self {
            Self::Demo => {
                let db = Connection::open_in_memory()?;
                db.execute_batch(include_str!("demo.sql"))?;
                db
            }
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
        crate::logging::operation(
            self,
            "catalog",
            || {
                if self.pg() {
                    return pg::catalog(self);
                }
                let db = self.sqlite()?;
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
                })
            },
            |v| v.tables.len(),
        )
    }
    pub fn describe(&self, schema: &str, name: &str) -> Result<Table> {
        crate::logging::operation(
            self,
            "describe",
            || {
                if self.pg() {
                    return pg::describe(self, schema, name);
                }
                let db = self.sqlite()?;
                let (ddl,view)=db.query_row("SELECT sql,type='view' FROM sqlite_schema WHERE name=?1 AND type IN ('table','view')",[name],|r|Ok((r.get(0)?,r.get(1)?)))?;
                let mut t = Table {
                    schema: schema.into(),
                    name: name.into(),
                    ddl,
                    view,
                    loaded: true,
                    relation: if view { "Views" } else { "Tables" },
                    groups: vec![],
                };
                let mut cols = db.prepare(
                    "SELECT name,type,pk,\"notnull\" FROM pragma_table_xinfo(?1) ORDER BY cid",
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
                    t.add(COL, name, format!("{ty}{suffix}"))
                }
                keys.sort();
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
                let mut foreign = db.prepare(
                "SELECT \"from\",\"table\",coalesce(\"to\",'PK') FROM pragma_foreign_key_list(?1)",
            )?;
                let mut rows = foreign.query([&t.name])?;
                while let Some(r) = rows.next()? {
                    let name: String = r.get(0)?;
                    let target: String = r.get(1)?;
                    let column: String = r.get(2)?;

                    t.add(FK, name, format!("{target}.{column}"));
                }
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
                let mut inbound=db.prepare(r#"SELECT s.name, f."from", coalesce(f."to",'PK')
                FROM sqlite_schema s JOIN pragma_foreign_key_list(s.name) f
                WHERE s.type='table' AND instr(lower(s.sql),'references')>0 AND f."table"=?1 COLLATE NOCASE"#)?;
                let mut incoming = inbound.query([name])?;
                while let Some(r) = incoming.next()? {
                    t.add(
                        REFS,
                        format!("{}.{}", r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                        r.get(2)?,
                    );
                }
                Ok(t)
            },
            |v| v.groups.len(),
        )
    }
    pub fn query(&self, sql: &str) -> Result<Grid> {
        crate::logging::operation(
            self,
            "query",
            || {
                let mut grid = Grid::default();
                self.scan(sql, true, &mut grid)?;
                Ok(grid)
            },
            |grid| grid.rows.len(),
        )
    }
    pub fn scan(&self, sql: &str, preview: bool, sink: &mut dyn RowSink) -> Result<()> {
        ensure!(!sql.trim().is_empty(), tr::enter_sql());
        if self.pg() {
            return pg::scan(self, sql, preview, sink);
        }
        let db = self.sqlite()?;
        // Reset the SQLite watchdog on progress, so a long export can keep streaming.
        let last_row = std::sync::Arc::new(std::sync::Mutex::new(Instant::now()));
        let timer = last_row.clone();
        db.progress_handler(
            1000,
            Some(move || timer.lock().unwrap().elapsed() > Duration::from_secs(5)),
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
        let mut seen = 0;
        while let Some(row) = cursor.next()? {
            let mut cells = Vec::with_capacity(count);
            for i in 0..count {
                cells.push(match row.get_ref(i)? {
                    ValueRef::Null => Cell::new("NULL", Kind::Null),
                    ValueRef::Integer(n) => Cell::new(n.to_string(), Kind::Number),
                    ValueRef::Real(n) => Cell::new(n.to_string(), Kind::Number),
                    ValueRef::Text(s) => Cell::new(String::from_utf8_lossy(s), Kind::Text),
                    ValueRef::Blob(b) => {
                        use std::fmt::Write;
                        let mut hex = String::with_capacity(2 + b.len() * 2);
                        hex.push_str("0x");
                        for byte in b {
                            write!(&mut hex, "{byte:02x}")?;
                        }
                        Cell::new(hex, Kind::Text)
                    }
                });
            }
            sink.row(cells)?;
            seen += 1;
            if preview && seen > LIMIT {
                break;
            }
            *last_row.lock().unwrap() = Instant::now();
        }
        Ok(())
    }
}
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
        "Materialized views" => tr::materialized_views(),
        "Foreign tables" => tr::foreign_tables(),
        "Partitioned tables" => tr::partitioned_tables(),
        _ => key,
    }
}
