//! Embedded DuckDB. The engine is linked statically, so a profile is only a file.
//!
//! DuckDB allows a single read-write process per file, even for readers. Every
//! operation in this process therefore shares one database instance and takes
//! its own connection to it. The instance closes with its last connection, which
//! also releases the file for other tools.
use super::{
    catalog::{Category, PAGE_SIZE},
    search::Hit,
    symbols::{Kind as SymbolKind, Symbol, Symbols},
    *,
};
use crate::editor::Dialect;
use duckdb::{
    AccessMode, Config, Connection, params,
    types::{TimeUnit, Value, ValueRef},
};
use sqlparser::{
    dialect::DuckDbDialect,
    tokenizer::{Token, Tokenizer},
};
use std::{
    collections::HashMap,
    ops::Deref,
    path::Path,
    sync::{Arc, LazyLock, Mutex, Weak},
};

struct Instance {
    root: Mutex<Connection>,
}

/// A connection with its own transaction state on the process-wide instance.
pub struct Handle {
    conn: Connection,
    _instance: Arc<Instance>,
}
impl Deref for Handle {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

static OPEN: LazyLock<Mutex<HashMap<PathBuf, Weak<Instance>>>> = LazyLock::new(Default::default);

fn open_file(path: &Path) -> Result<Connection> {
    match Connection::open_with_flags(path, Config::default()) {
        Ok(conn) => Ok(conn),
        // A file on read-only media must still be queryable.
        Err(err) => Config::default()
            .access_mode(AccessMode::ReadOnly)
            .and_then(|config| Connection::open_with_flags(path, config))
            .map_err(|_| err)
            .context(tr::open_duckdb()),
    }
}

/// Never recreate a database that was moved or deleted after it was opened.
pub(super) fn connect(path: &Path) -> Result<Handle> {
    let key = std::fs::canonicalize(path).context(tr::open_duckdb())?;
    let instance = {
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        match open.get(&key).and_then(Weak::upgrade) {
            Some(instance) => instance,
            None => {
                let instance = Arc::new(Instance {
                    // The canonical key is only for sharing. Windows verbatim paths are not for DuckDB.
                    root: Mutex::new(open_file(path)?),
                });
                open.insert(key, Arc::downgrade(&instance));
                instance
            }
        }
    };
    let conn = instance
        .root
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .try_clone()
        .context(tr::open_duckdb())?;
    Ok(Handle {
        conn,
        _instance: instance,
    })
}

/// Create an empty database file, refusing to touch an existing one.
pub fn create(path: &Path) -> Result<()> {
    ensure!(!path.exists(), tr::sqlite_file_exists());
    let conn = Connection::open(path).context(tr::open_duckdb())?;
    conn.execute_batch("CHECKPOINT")?;
    conn.close().map_err(|(_, err)| err)?;
    Ok(())
}

/// Metadata and browsing never write. DuckDB rejects any change inside this transaction.
fn read_only<'a>(db: &Connection, cancel: &'a Cancel) -> Result<impl Drop + use<'a>> {
    let handle = db.interrupt_handle();
    let registration = cancel.register(move || handle.interrupt())?;
    db.execute_batch("BEGIN TRANSACTION READ ONLY")?;
    Ok(registration)
}

/// The tokenizer knows quoted semicolons. A bare one separates statements.
fn single(sql: &str) -> Result<()> {
    let tokens = Tokenizer::new(&DuckDbDialect {}, sql)
        .tokenize()
        .map_err(|_| anyhow::anyhow!(tr::one_statement()))?;
    ensure!(!tokens.contains(&Token::SemiColon), tr::one_statement());
    Ok(())
}

/// False for input that has only whitespace, comments and semicolons.
pub(super) fn has_statement(sql: &str) -> bool {
    Tokenizer::new(&DuckDbDialect {}, sql)
        .tokenize()
        .map(|tokens| {
            tokens
                .iter()
                .any(|t| !matches!(t, Token::Whitespace(_) | Token::SemiColon))
        })
        .unwrap_or(true)
}

fn ddl(statement: &str) -> &str {
    statement.trim().trim_end_matches(';').trim_end()
}

// A name list column arrives as a DuckDB LIST of VARCHAR.
fn strings(value: Value) -> Vec<String> {
    match value {
        Value::List(items) | Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                Value::Text(s) | Value::Enum(s) => s,
                other => render(&other, false),
            })
            .collect(),
        _ => vec![],
    }
}

const DEFINITION: &str = "
    SELECT sql, FALSE FROM duckdb_tables()
    WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
    UNION ALL
    SELECT sql, TRUE FROM duckdb_views()
    WHERE database_name = current_database() AND schema_name = $1 AND view_name = $2";

const COLUMNS: &str = "
    SELECT column_name, data_type, is_nullable, column_default IS NOT NULL, coalesce(is_generated, FALSE)
    FROM duckdb_columns()
    WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
    ORDER BY column_index";

const CONSTRAINTS: &str = "
    SELECT constraint_type, constraint_column_names, referenced_table, referenced_column_names,
           constraint_name, expression
    FROM duckdb_constraints()
    WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
    ORDER BY constraint_index";

const REFERENCES: &str = "
    SELECT table_name, constraint_name, constraint_column_names, referenced_column_names
    FROM duckdb_constraints()
    WHERE database_name = current_database() AND schema_name = $1
      AND constraint_type = 'FOREIGN KEY' AND referenced_table = $2
    ORDER BY table_name, constraint_index";

const INDEXES: &str = "
    SELECT index_name, is_unique, expressions, sql FROM duckdb_indexes()
    WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
    ORDER BY index_name";

const TRIGGERS: &str = "
    SELECT trigger_name, sql FROM duckdb_triggers()
    WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
    ORDER BY trigger_name";

pub(super) fn catalog(source: &Source, path: &Path, cancel: &Cancel) -> Result<Catalog> {
    let db = connect(path)?;
    let _guard = read_only(&db, cancel)?;
    let mut schemas = Vec::<String>::new();
    let mut statement = db.prepare(
        "SELECT schema_name FROM duckdb_schemas()
         WHERE database_name = current_database()
           AND schema_name NOT IN ('main', 'information_schema', 'pg_catalog')",
    )?;
    for name in statement.query_map([], |r| r.get::<_, String>(0))? {
        schemas.push(name?);
    }
    let mut statement = db.prepare(
        "SELECT schema_name, table_name, FALSE FROM duckdb_tables()
         WHERE database_name = current_database() AND NOT internal AND NOT temporary
         UNION ALL
         SELECT schema_name, view_name, TRUE FROM duckdb_views()
         WHERE database_name = current_database() AND NOT internal AND NOT temporary",
    )?;
    let mut tables = Vec::new();
    for row in statement.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, bool>(2)?,
        ))
    })? {
        let (schema, name, view) = row?;
        if schema != "main" && !schemas.contains(&schema) {
            schemas.push(schema.clone());
        }
        tables.push(Table {
            schema,
            name,
            view,
            relation: if view { "Views" } else { "Tables" },
            ..Default::default()
        });
    }
    // The tree expects relations grouped by schema, then by kind.
    schemas.sort();
    schemas.insert(0, "main".into());
    let rank = |schema: &str| schemas.iter().position(|s| s == schema);
    tables.sort_by(|a, b| {
        (rank(&a.schema), a.view, &a.name).cmp(&(rank(&b.schema), b.view, &b.name))
    });
    cancel.check()?;
    Ok(Catalog {
        tables,
        schemas,
        namespace: Namespace::fixed(source.label(), "main".into()),
        ..Default::default()
    })
}

pub(super) fn describe(path: &Path, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
    let db = connect(path)?;
    let _guard = read_only(&db, cancel)?;
    let (sql, view) = {
        let mut statement = db.prepare(DEFINITION)?;
        let mut rows = statement.query(params![schema, name])?;
        let row = rows
            .next()?
            .context(tr::duckdb_table_missing(format!("{schema}.{name}")))?;
        (
            row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            row.get::<_, bool>(1)?,
        )
    };
    let mut t = Table {
        schema: schema.into(),
        name: name.into(),
        view,
        loaded: true,
        relation: if view { "Views" } else { "Tables" },
        // Rows are read-only until DuckDB gets a transactional edit plan.
        transactional: false,
        ..Default::default()
    };
    let mut script = vec![ddl(&sql).to_owned()];

    let mut primary = Vec::new();
    let mut unique = Vec::new();
    {
        let mut statement = db.prepare(CONSTRAINTS)?;
        let mut rows = statement.query(params![schema, name])?;
        while let Some(r) = rows.next()? {
            let kind: String = r.get(0)?;
            let local = strings(r.get(1)?);
            let target: Option<String> = r.get(2)?;
            let remote = strings(r.get(3)?);
            let label: String = r.get(4)?;
            match kind.as_str() {
                "PRIMARY KEY" => primary = local,
                "UNIQUE" => unique.push(local.join(", ")),
                "CHECK" => {
                    let expression: Option<String> = r.get(5)?;
                    t.add(CHECK, label, expression.unwrap_or_default())
                }
                "FOREIGN KEY" => {
                    if let Some(target) = target {
                        for (a, b) in local.iter().zip(&remote) {
                            t.link(&label, false, schema, &target, a, b);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if !primary.is_empty() {
        t.add(KEY, "PRIMARY KEY".into(), primary.join(", "));
    }
    for columns in unique {
        t.add(KEY, "UNIQUE".into(), columns);
    }
    {
        let mut statement = db.prepare(REFERENCES)?;
        let mut rows = statement.query(params![schema, name])?;
        while let Some(r) = rows.next()? {
            let from: String = r.get(0)?;
            let label: String = r.get(1)?;
            let theirs = strings(r.get(2)?);
            let ours = strings(r.get(3)?);
            for (their, our) in theirs.iter().zip(&ours) {
                t.link(&label, true, schema, &from, our, their);
            }
        }
    }
    t.link_groups();

    {
        let mut statement = db.prepare(COLUMNS)?;
        let mut rows = statement.query(params![schema, name])?;
        while let Some(r) = rows.next()? {
            let column: String = r.get(0)?;
            let ty: String = r.get(1)?;
            let nullable: bool = r.get(2)?;
            let key = primary.contains(&column);
            let suffix = if key {
                " · PK"
            } else if !nullable {
                " NOT NULL"
            } else {
                ""
            };
            t.add(COL, column.clone(), format!("{ty}{suffix}"));
            t.fields.push(edit::Field {
                name: column,
                editor: edit::Editor::declared(&ty),
                ty,
                nullable: nullable && !key,
                generated: r.get(4)?,
                defaulted: r.get(3)?,
            });
        }
    }
    t.primary = primary;

    {
        let mut statement = db.prepare(INDEXES)?;
        let mut rows = statement.query(params![schema, name])?;
        while let Some(r) = rows.next()? {
            let columns = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let tag = if r.get::<_, bool>(1)? { "UNIQUE " } else { "" };
            t.add(
                IDX,
                r.get(0)?,
                format!("{tag}({})", columns.trim_matches(['[', ']'])),
            );
            if let Some(sql) = r.get::<_, Option<String>>(3)? {
                script.push(ddl(&sql).to_owned());
            }
        }
    }
    // Triggers are optional metadata. Never lose the table over them.
    if let Ok(mut statement) = db.prepare(TRIGGERS)
        && let Ok(mut rows) = statement.query(params![schema, name])
    {
        while let Some(r) = rows.next()? {
            let sql: String = r.get(1)?;
            script.push(ddl(&sql).to_owned());
            t.add(TRIGGER, r.get(0)?, sql);
        }
    }
    cancel.check()?;
    t.ddl = format!("{};", script.join(";\n\n"));
    let order = [COL, KEY, IDX, FK, REFS, CHECK, TRIGGER];
    t.groups
        .sort_by_key(|g| order.iter().position(|title| *title == g.title));
    Ok(t)
}

pub(super) fn scan(
    source: &Source,
    path: &Path,
    read: &Read,
    preview: bool,
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<Namespace> {
    let namespace = Namespace::fixed(source.label(), "main".into());
    namespace.check(read)?;
    let paged = preview && read.browse.is_some();
    let sql = if paged {
        format!(
            "{} LIMIT {} OFFSET {}",
            read.text(),
            read.limit + 1,
            read.offset
        )
    } else {
        read.text().to_owned()
    };
    single(&sql)?;
    let db = connect(path)?;
    let _guard = read_only(&db, cancel)?;
    let mut statement = db.prepare(&sql)?;
    ensure!(statement.column_count() > 0, tr::one_statement());
    statement.execute([])?;
    let names = statement.column_names();
    let count = names.len();
    sink.columns(names)?;
    let mut rows = statement.raw_query();
    let mut seen = if paged { read.offset } else { 0 };
    while let Some(row) = rows.next()? {
        if preview && seen < read.offset {
            seen += 1;
            continue;
        }
        sink.row(cells(row, count)?)?;
        seen += 1;
        if preview && seen > read.offset + read.limit {
            break;
        }
        if seen.is_multiple_of(1024) {
            cancel.check()?;
        }
    }
    Ok(namespace)
}

fn objects_sql(kind: Category, schema: &str) -> Result<String> {
    let schema = Dialect::DuckDb.text_literal(schema);
    Ok(match kind {
        Category::Functions | Category::Aggregates | Category::WindowFunctions => {
            let types = match kind {
                Category::Functions => "'scalar', 'macro', 'table', 'table_macro'",
                Category::Aggregates => "'aggregate'",
                _ => "'window'",
            };
            format!(
                "SELECT DISTINCT function_name, coalesce(CAST(parameters AS VARCHAR), '[]'),
                    coalesce(nullif(return_type, ''), function_type), internal
                 FROM duckdb_functions()
                 WHERE schema_name = {schema} AND function_type IN ({types}) ORDER BY 1, 2, 3"
            )
        }
        Category::Types => format!(
            "SELECT type_name, logical_type, FALSE FROM duckdb_types()
             WHERE schema_name = {schema} ORDER BY 1, 2"
        ),
        Category::Sequences => format!(
            "SELECT sequence_name, 'BIGINT · step ' || CAST(increment_by AS VARCHAR), FALSE
             FROM duckdb_sequences()
             WHERE database_name = current_database() AND schema_name = {schema} ORDER BY 1"
        ),
        _ => bail!(tr::duckdb_category()),
    })
}

pub(super) fn items(
    path: &Path,
    schema: &str,
    kind: Category,
    offset: i64,
    cancel: &Cancel,
) -> Result<Vec<(String, String)>> {
    let sql = format!(
        "{} LIMIT {} OFFSET {offset}",
        objects_sql(kind, schema)?,
        PAGE_SIZE + 1
    );
    let routine = matches!(
        kind,
        Category::Functions | Category::Aggregates | Category::WindowFunctions
    );
    let db = connect(path)?;
    let _guard = read_only(&db, cancel)?;
    let mut statement = db.prepare(&sql)?;
    let mut rows = statement.query([])?;
    let mut items = Vec::new();
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let detail: String = r.get(1)?;
        items.push(if routine {
            let tag = if r.get::<_, bool>(3)? {
                " · built-in"
            } else {
                ""
            };
            (
                format!("{name}({})", detail.trim_matches(['[', ']'])),
                format!("{}{tag}", r.get::<_, String>(2)?),
            )
        } else {
            (name, detail)
        });
    }
    Ok(items)
}

pub(super) fn search(
    path: &Path,
    prefix: &str,
    limit: i64,
    offset: i64,
    cancel: &Cancel,
) -> Result<Vec<Hit>> {
    let sql = format!(
        "SELECT schema_name, table_name, 't', '', '', '' FROM duckdb_tables()
         WHERE database_name = current_database() AND NOT internal AND NOT temporary
           AND starts_with(lower(table_name), $1)
         UNION ALL
         SELECT schema_name, view_name, 'v', '', '', '' FROM duckdb_views()
         WHERE database_name = current_database() AND NOT internal AND NOT temporary
           AND starts_with(lower(view_name), $1)
         UNION ALL
         SELECT schema_name, column_name, 'c', table_name, data_type, '' FROM duckdb_columns()
         WHERE database_name = current_database() AND NOT internal
           AND starts_with(lower(column_name), $1)
         UNION ALL
         SELECT * FROM (
            SELECT DISTINCT 'main', function_name,
                CASE function_type WHEN 'aggregate' THEN 'a' WHEN 'window' THEN 'w' ELSE 'f' END,
                '', coalesce(return_type, ''), ''
            FROM duckdb_functions()
            WHERE function_type <> 'pragma' AND starts_with(lower(function_name), $1))
         ORDER BY 2, 1, 3, 4, 5 LIMIT {limit} OFFSET {offset}"
    );
    let db = connect(path)?;
    let _guard = read_only(&db, cancel)?;
    let mut statement = db.prepare(&sql)?;
    let mut rows = statement.query(params![prefix.to_lowercase()])?;
    let mut hits = Vec::new();
    while let Some(r) = rows.next()? {
        hits.push(Hit::from_row([
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ])?);
    }
    Ok(hits)
}

pub(super) fn symbols(path: &Path) -> Result<Symbols> {
    let db = connect(path)?;
    db.execute_batch("BEGIN TRANSACTION READ ONLY")?;
    let mut out = Symbols::default();
    out.path.push("main".into());
    let mut statement = db.prepare(
        "SELECT DISTINCT function_name, function_type, coalesce(CAST(parameters AS VARCHAR), '[]'),
                coalesce(return_type, ''), left(coalesce(description, ''), 512)
         FROM duckdb_functions() WHERE function_type <> 'pragma' ORDER BY 1, 3 LIMIT 16384",
    )?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        let kind = match r.get::<_, String>(1)?.as_str() {
            "aggregate" => SymbolKind::Aggregate,
            "window" => SymbolKind::Window,
            "table" | "table_macro" => SymbolKind::Module,
            _ => SymbolKind::Function,
        };
        out.items.push(Symbol {
            schema: String::new(),
            name: r.get(0)?,
            kind,
            signature: r.get::<_, String>(2)?.trim_matches(['[', ']']).to_owned(),
            result: r.get(3)?,
            visible: true,
            description: r.get(4)?,
        });
    }
    let mut statement = db.prepare(
        "SELECT DISTINCT type_name, logical_type FROM duckdb_types() ORDER BY 1 LIMIT 4096",
    )?;
    let mut rows = statement.query([])?;
    while let Some(r) = rows.next()? {
        out.items.push(Symbol {
            schema: String::new(),
            name: r.get(0)?,
            kind: SymbolKind::Type,
            signature: String::new(),
            result: r.get(1)?,
            visible: true,
            description: String::new(),
        });
    }
    Ok(out)
}

pub(super) fn editor_columns(
    path: &Path,
    tables: &[symbols::Relation],
) -> Result<Vec<symbols::Columns>> {
    let db = connect(path)?;
    db.execute_batch("BEGIN TRANSACTION READ ONLY")?;
    let mut statement = db.prepare(
        "SELECT column_name, data_type FROM duckdb_columns()
         WHERE database_name = current_database() AND schema_name = $1 AND table_name = $2
         ORDER BY column_index",
    )?;
    tables
        .iter()
        .map(|(schema, name)| -> Result<symbols::Columns> {
            Ok(statement
                .query_map(params![schema, name], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<duckdb::Result<_>>()?)
        })
        .collect()
}

/// Convert a row to display cells. The client library panics on a few exotic types.
pub(crate) fn cells(row: &duckdb::Row<'_>, count: usize) -> Result<Vec<Cell>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        (0..count)
            .map(|i| Ok::<_, anyhow::Error>(cell(row.get_ref(i)?)))
            .collect::<Result<Vec<_>>>()
    }))
    .map_err(|_| anyhow::anyhow!(tr::driver_unavailable()))?
}

fn cell(value: ValueRef<'_>) -> Cell {
    let number = |text: String| Cell::new(text, Kind::Number);
    match value {
        ValueRef::Null => Cell::null(),
        ValueRef::Boolean(b) => Cell::new(b.to_string(), Kind::Bool),
        ValueRef::TinyInt(n) => number(n.to_string()),
        ValueRef::SmallInt(n) => number(n.to_string()),
        ValueRef::Int(n) => number(n.to_string()),
        ValueRef::BigInt(n) => number(n.to_string()),
        ValueRef::HugeInt(n) => number(n.to_string()),
        ValueRef::UTinyInt(n) => number(n.to_string()),
        ValueRef::USmallInt(n) => number(n.to_string()),
        ValueRef::UInt(n) => number(n.to_string()),
        ValueRef::UBigInt(n) => number(n.to_string()),
        ValueRef::UHugeInt(n) => number(n.to_string()),
        ValueRef::Float(n) => number(n.to_string()),
        ValueRef::Double(n) => number(n.to_string()),
        ValueRef::Decimal(n) => number(n.to_string()),
        ValueRef::Text(s) => Cell::new(String::from_utf8_lossy(s), Kind::Text),
        ValueRef::Blob(b) | ValueRef::Geometry(b) => Cell::binary(b),
        other => Cell::new(render(&Value::from(other), false), Kind::Text),
    }
}

// Days since 1970-01-01 to a proleptic Gregorian date.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn date(days: i64) -> String {
    let (year, month, day) = civil(days);
    format!("{year:04}-{month:02}-{day:02}")
}

const DAY_NANOS: i128 = 86_400_000_000_000;

// Wall-clock time with a trimmed fraction, like DuckDB prints it.
fn clock(nanos: i128) -> String {
    let seconds = nanos / 1_000_000_000;
    let mut text = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    let fraction = nanos % 1_000_000_000;
    if fraction != 0 {
        text.push_str(format!(".{fraction:09}").trim_end_matches('0'));
    }
    text
}

fn nanos(unit: TimeUnit, value: i64) -> i128 {
    i128::from(value)
        * match unit {
            TimeUnit::Second => 1_000_000_000,
            TimeUnit::Millisecond => 1_000_000,
            TimeUnit::Microsecond => 1_000,
            TimeUnit::Nanosecond => 1,
        }
}

fn timestamp(unit: TimeUnit, value: i64) -> String {
    match value {
        i64::MAX => return "infinity".into(),
        i64::MIN => return "-infinity".into(),
        _ => {}
    }
    let total = nanos(unit, value);
    format!(
        "{} {}",
        date(total.div_euclid(DAY_NANOS) as i64),
        clock(total.rem_euclid(DAY_NANOS))
    )
}

fn interval(months: i32, days: i32, nanoseconds: i64) -> String {
    let unit = |n: i64, name: &str| format!("{n} {name}{}", if n.abs() == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    let (years, months) = (months / 12, months % 12);
    if years != 0 {
        parts.push(unit(years.into(), "year"));
    }
    if months != 0 {
        parts.push(unit(months.into(), "month"));
    }
    if days != 0 {
        parts.push(unit(days.into(), "day"));
    }
    if nanoseconds != 0 || parts.is_empty() {
        let sign = if nanoseconds < 0 { "-" } else { "" };
        parts.push(format!("{sign}{}", clock(i128::from(nanoseconds).abs())));
    }
    parts.join(" ")
}

// Text for any value. Nested strings are quoted so that lists stay unambiguous.
fn render(value: &Value, nested: bool) -> String {
    let join = |items: &[Value]| {
        items
            .iter()
            .map(|item| render(item, true))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match value {
        Value::Null => "NULL".into(),
        Value::Boolean(b) => b.to_string(),
        Value::TinyInt(n) => n.to_string(),
        Value::SmallInt(n) => n.to_string(),
        Value::Int(n) => n.to_string(),
        Value::BigInt(n) => n.to_string(),
        Value::HugeInt(n) => n.to_string(),
        Value::UHugeInt(n) => n.to_string(),
        Value::UTinyInt(n) => n.to_string(),
        Value::USmallInt(n) => n.to_string(),
        Value::UInt(n) => n.to_string(),
        Value::UBigInt(n) => n.to_string(),
        Value::Float(n) => n.to_string(),
        Value::Double(n) => n.to_string(),
        Value::Decimal(n) => n.to_string(),
        Value::Timestamp(unit, n) => timestamp(*unit, *n),
        Value::Date32(days) if *days == i32::MAX => "infinity".into(),
        Value::Date32(days) if *days == i32::MIN => "-infinity".into(),
        Value::Date32(days) => date(i64::from(*days)),
        Value::Time64(unit, n) => clock(nanos(*unit, *n).rem_euclid(DAY_NANOS)),
        Value::Interval {
            months,
            days,
            nanos,
        } => interval(*months, *days, *nanos),
        Value::Text(s) | Value::Enum(s) if nested => format!("'{}'", s.replace('\'', "''")),
        Value::Text(s) | Value::Enum(s) => s.clone(),
        Value::Blob(bytes) | Value::Geometry(bytes) => Cell::binary(bytes).text,
        Value::List(items) | Value::Array(items) => format!("[{}]", join(items)),
        Value::Struct(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, item)| format!("'{}': {}", key.replace('\'', "''"), render(item, true)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Map(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(key, item)| format!("{}={}", render(key, true), render(item, true)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Union(inner) => render(inner, nested),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests;
