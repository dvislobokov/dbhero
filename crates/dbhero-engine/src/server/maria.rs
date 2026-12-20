use super::*;
use mysql::{Conn, OptsBuilder, SslOpts, Value, prelude::Queryable};

pub(super) fn connect(p: &Profile) -> Result<Conn> {
    connect_with_read_timeout(
        p,
        p.options
            .statement_time()
            .map(|d| d + Duration::from_secs(2)),
    )
}

// DDL needs a bounded wait even if ordinary reads have no statement timeout.
pub(super) fn connect_with_read_timeout(
    p: &Profile,
    read_timeout: Option<Duration>,
) -> Result<Conn> {
    let o = &p.options;
    let mut opts = OptsBuilder::new()
        .ip_or_hostname(Some(o.host.as_str()))
        .tcp_port(o.port)
        .user(Some(p.user.as_str()))
        .pass(Some(p.password.as_str()))
        .db_name(Some(o.database.as_str()))
        .prefer_socket(false)
        .additional_capabilities(mysql::consts::CapabilityFlags::CLIENT_FOUND_ROWS)
        .tcp_connect_timeout(Some(o.connect_time()))
        .read_timeout(read_timeout)
        .write_timeout(Some(o.connect_time()))
        .local_infile_handler(Some(mysql::LocalInfileHandler::new(|_, _| {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        })));
    if o.tls != Tls::Disable {
        let trust = o.tls == Tls::Require;
        let ssl = SslOpts::default()
            .with_root_cert_path(o.ca.clone())
            .with_danger_accept_invalid_certs(trust)
            .with_danger_skip_domain_validation(trust);
        opts = opts.ssl_opts(ssl);
    }
    let mut conn = Conn::new(opts)?;
    conn.query_drop("SET NAMES utf8mb4")?;
    if o.statement_timeout != 0 {
        conn.query_drop(match p.engine {
            Engine::Maria => format!(
                "SET SESSION max_statement_time = {:.3}",
                o.statement_timeout as f64 / 1000.
            ),
            _ => format!("SET SESSION max_execution_time = {}", o.statement_timeout),
        })?;
    }
    Ok(conn)
}

pub(super) fn metadata(conn: &mut Conn, sql: &str, params: &[&str]) -> Result<Vec<Vec<String>>> {
    let rows: Vec<mysql::Row> = if params.is_empty() {
        conn.query(sql)?
    } else {
        conn.exec(sql, params.to_vec())?
    };
    Ok(rows
        .into_iter()
        .map(|row| {
            row.unwrap()
                .into_iter()
                .map(|value| match value {
                    Value::Bytes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Value::NULL => String::new(),
                    v => v.as_sql(true),
                })
                .collect()
        })
        .collect())
}

pub(super) fn register<'a>(
    p: &Arc<Profile>,
    conn: &Conn,
    cancel: &'a Cancel,
) -> Result<execution::Registration<'a>> {
    let id = conn.connection_id();
    let control = p.clone();
    cancel.register(move || {
        if connect(&control)
            .and_then(|mut c| Ok(c.query_drop(format!("KILL QUERY {id}"))?))
            .is_err()
        {
            tracing::warn!("Failed to cancel MySQL query");
        }
    })
}

pub(super) fn types(columns: &[mysql::Column]) -> Vec<Option<Temporal>> {
    use mysql::consts::ColumnType::*;
    columns
        .iter()
        .map(|column| match column.column_type() {
            MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => Some(Temporal::Date),
            MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => Some(Temporal::Time),
            MYSQL_TYPE_DATETIME
            | MYSQL_TYPE_DATETIME2
            | MYSQL_TYPE_TIMESTAMP
            | MYSQL_TYPE_TIMESTAMP2 => Some(Temporal::Timestamp),
            _ => None,
        })
        .collect()
}

pub(super) fn scan(
    p: &Arc<Profile>,
    conn: &mut Conn,
    read: &Read,
    preview: bool,
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<()> {
    let _registration = register(p, conn, cancel)?;
    conn.query_drop("START TRANSACTION READ ONLY")?;
    if preview && read.browse.is_none() {
        conn.query_drop(format!("SET SESSION sql_select_limit = {}", read.end()?))?;
    }
    cancel.check()?;
    let sql = if preview && read.browse.is_some() {
        format!(
            "{} LIMIT {} OFFSET {}",
            read.text(),
            read.limit + 1,
            read.offset
        )
    } else {
        read.text().to_owned()
    };
    let result = conn.exec_iter(sql, ())?;
    let columns = result.columns().as_ref().to_vec();
    ensure!(!columns.is_empty(), tr::one_statement());
    sink.columns(columns.iter().map(|c| c.name_str().into_owned()).collect())?;
    if preview {
        sink.temporal_columns(types(&columns));
    }
    let skip = if preview && read.browse.is_none() {
        read.offset
    } else {
        0
    };
    for (i, row) in result.enumerate() {
        let row = row?;
        cancel.check()?;
        if i < skip {
            continue;
        }
        let cells = row
            .unwrap()
            .into_iter()
            .zip(&columns)
            .map(|(value, col)| cell(value, col))
            .collect();
        sink.row(cells)?;
        if preview && i - skip >= read.limit {
            break;
        }
    }
    conn.query_drop("ROLLBACK")?;
    Ok(())
}

pub(super) fn cell(value: Value, col: &mysql::Column) -> Cell {
    use mysql::consts::ColumnType::*;
    match value {
        Value::NULL => Cell::null(),
        Value::Bytes(bytes) => {
            let ty = col.column_type();
            if ty.is_numeric_type() {
                Cell::new(String::from_utf8_lossy(&bytes), Kind::Number)
            } else if col.character_set() == 63
                && !matches!(ty, MYSQL_TYPE_JSON | MYSQL_TYPE_ENUM | MYSQL_TYPE_SET)
            {
                Cell::binary(&bytes)
            } else {
                match String::from_utf8(bytes) {
                    Ok(text) => Cell::new(text, Kind::Text),
                    Err(e) => Cell::binary(e.as_bytes()),
                }
            }
        }
        Value::Date(y, m, d, h, mi, s, micros) => {
            let mut text = format!("{y:04}-{m:02}-{d:02}");
            if !matches!(col.column_type(), MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE) {
                text.push_str(&format!(" {h:02}:{mi:02}:{s:02}"));
                if micros != 0 {
                    text.push_str(&format!(".{micros:06}"));
                }
            }
            Cell::new(text, Kind::Text)
        }
        v @ Value::Time(..) => Cell::new(v.as_sql(true).trim_matches('\''), Kind::Text),
        number => Cell::new(number.as_sql(true), Kind::Number),
    }
}

fn params(query: &edit::Sql) -> Result<Vec<Value>> {
    query
        .args
        .iter()
        .map(|v| {
            Ok(match v.kind {
                Kind::Null => Value::NULL,
                Kind::Bool => Value::Int(i64::from(v.text == "t")),
                Kind::Binary => Value::Bytes(edit::bytes(v)?),
                _ => Value::Bytes(v.text.as_bytes().to_vec()),
            })
        })
        .collect()
}
impl edit::Transaction for Conn {
    fn compare(&mut self, query: &edit::Sql, original: &[Cell]) -> Result<bool> {
        let mut rows: Vec<mysql::Row> = self.exec(&query.sql, params(query)?)?;
        ensure!(rows.len() <= 1, tr::edit_ambiguous());
        if rows.len() != 1 {
            return Ok(false);
        }
        let row = rows.remove(0);
        let columns = row.columns();
        Ok(row
            .unwrap()
            .into_iter()
            .zip(columns.iter())
            .map(|(value, col)| cell(value, col))
            .eq(original.iter().cloned()))
    }
    fn write(&mut self, query: &edit::Sql) -> Result<u64> {
        self.exec_drop(&query.sql, params(query)?)?;
        Ok(self.affected_rows())
    }
}
