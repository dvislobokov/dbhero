//! Windows local SQL Server transport. Microsoft ODBC speaks Shared Memory
//! (LPC) natively. This path never falls back to TCP or named pipes.
use super::*;
use odbc_api::{
    ConnectionOptions, Cursor, CursorImpl, DataType, IntoParameter,
    handles::{AsStatementRef, Statement},
    parameter::InputParameter,
    sys,
};
use std::sync::Mutex;

pub(in crate::db::server) struct Session {
    db: odbc_api::Connection<'static>,
    pub(super) timeout: Option<Duration>,
}

fn instance(host: &str) -> Result<String> {
    let (machine, instance) = host
        .split_once('\\')
        .map_or((host, None), |(m, i)| (m, Some(i)));
    let local = matches!(
        machine.to_ascii_lowercase().as_str(),
        "." | "(local)" | "localhost" | "127.0.0.1" | "::1"
    ) || std::env::var("COMPUTERNAME")
        .is_ok_and(|name| machine.eq_ignore_ascii_case(&name));
    ensure!(local, tr::ms_local_hint());
    if let Some(name) = instance {
        ensure!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '#')),
            tr::ms_local_hint()
        );
        Ok(format!("lpc:.\\{name}"))
    } else {
        Ok("lpc:.".to_owned())
    }
}

fn attribute(target: &mut String, key: &str, value: &str) -> Result<()> {
    ensure!(!value.contains('\0'), tr::ms_required());
    target.push_str(key);
    target.push_str("={");
    for c in value.chars() {
        target.push(c);
        if c == '}' {
            target.push('}');
        }
    }
    target.push_str("};");
    Ok(())
}

type Param = Box<dyn InputParameter>;

impl Session {
    pub(super) fn open(profile: &Profile) -> Result<Self> {
        let options = &profile.options;
        let server = instance(&options.host)?;
        let env = odbc_api::environment()?;
        let installed = env.drivers()?;
        let driver = [
            "ODBC Driver 18 for SQL Server",
            "ODBC Driver 17 for SQL Server",
        ]
        .into_iter()
        .find(|name| installed.iter().any(|d| d.description == *name))
        .context(tr::ms_odbc_missing())?;
        let mut connection = Zeroizing::new(format!(
            "Driver={{{driver}}};Server={server};APP=DB Hero;Encrypt=no;"
        ));
        if !options.database.is_empty() {
            attribute(&mut connection, "Database", &options.database)?;
        }
        if options.windows_auth {
            connection.push_str("Trusted_Connection=Yes;");
        } else {
            attribute(&mut connection, "UID", &profile.user)?;
            attribute(&mut connection, "PWD", &profile.password)?;
        }
        let db = env.connect_with_connection_string(
            &connection,
            ConnectionOptions {
                login_timeout_sec: Some(options.connect_timeout),
                ..Default::default()
            },
        )?;
        let mut session = Session {
            db,
            timeout: options.statement_time(),
        };
        let check = session.metadata(
            "SELECT CONVERT(nvarchar(40),CONNECTIONPROPERTY('net_transport'))",
            &[],
        )?;
        ensure!(
            check
                .first()
                .and_then(|row| row.first())
                .is_some_and(|s| s.eq_ignore_ascii_case("shared memory")),
            tr::ms_local_failed()
        );
        Ok(session)
    }

    pub(super) fn batch(
        &mut self,
        sql: &str,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        self.run(sql, &[], cancel, sink, self.timeout).map(|_| ())
    }

    pub(super) fn command(&mut self, sql: &str) -> Result<()> {
        self.run(
            sql,
            &[],
            &Cancel::default(),
            &mut Grid {
                limit: 1,
                ..Default::default()
            },
            self.timeout.or(Some(Duration::from_secs(30))),
        )?;
        Ok(())
    }

    pub(super) fn metadata(&mut self, sql: &str, values: &[&str]) -> Result<Vec<Vec<String>>> {
        self.metadata_cancel(sql, values, &Cancel::default())
    }

    pub(super) fn metadata_cancel(
        &mut self,
        sql: &str,
        values: &[&str],
        cancel: &Cancel,
    ) -> Result<Vec<Vec<String>>> {
        let params: Vec<Param> = values
            .iter()
            .map(|s| Box::new((*s).into_parameter()) as Param)
            .collect();
        let mut grid = Grid::default();
        let sql = parameterized(sql, values.iter().map(|_| "nvarchar(4000)"));
        self.run(&sql, &params, cancel, &mut grid, self.timeout)?;
        Ok(grid
            .rows
            .into_iter()
            .map(|row| {
                row.iter()
                    .map(|v| {
                        if v.kind == Kind::Null {
                            String::new()
                        } else {
                            v.text.clone()
                        }
                    })
                    .collect()
            })
            .collect())
    }

    fn run(
        &self,
        sql: &str,
        params: &[Param],
        cancel: &Cancel,
        sink: &mut dyn RowSink,
        timeout: Option<Duration>,
    ) -> Result<u64> {
        cancel.check()?;
        let mut stmt = self.db.preallocate()?;
        if let Some(limit) = timeout {
            stmt.set_query_timeout_sec(limit.as_millis().div_ceil(1000).max(1) as usize)?;
        }
        let handle = ActiveStatement::new(stmt.as_stmt_ref().as_sys());
        let target = handle.0.clone();
        let _registration = cancel.register(move || {
            let lock = target.lock().unwrap();
            if let Some(ptr) = *lock {
                // SAFETY: SQLCancel is the ODBC operation allowed from another
                // thread. ActiveStatement's drop synchronizes before SQLFreeHandle.
                let _ = unsafe { sys::SQLCancel(sys::HStmt(ptr as *mut _)) };
            }
        })?;
        cancel.check()?;
        // Keep the underlying statement alive past intermediate row counts:
        // an UPDATE followed by SELECT is one batch and may have later errors.
        if let Some(cursor) = stmt.execute(sql, params)? {
            cursor.into_stmt();
        }
        let mut raw = stmt.as_stmt_ref();
        let mut affected = 0u64;
        loop {
            let count = raw.num_result_cols().into_result(&raw)?;
            if count > 0 {
                // SAFETY: SQLNumResultCols confirms a cursor is active.
                // No application column buffers are bound on this statement.
                let mut cursor = unsafe { CursorImpl::new(raw) };
                fetch(&mut cursor, count as u16, cancel, sink)?;
                raw = cursor.into_stmt();
            } else {
                let rows = raw.row_count().into_result(&raw)?;
                if rows >= 0 {
                    sink.affected(rows as u64);
                }
                if rows > 0 {
                    affected = affected.saturating_add(rows as u64);
                }
            }
            // SAFETY: fetching was row-at-a-time and has finished. There are
            // no bound output columns which could outlive a schema change.
            if !unsafe { raw.more_results() }.into_result_bool(&raw)? {
                break;
            }
        }
        Ok(affected)
    }
}

struct ActiveStatement(Arc<Mutex<Option<usize>>>);
impl ActiveStatement {
    fn new(handle: sys::HStmt) -> Self {
        Self(Arc::new(Mutex::new(Some(handle.0 as usize))))
    }
}
impl Drop for ActiveStatement {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

fn fetch(
    cursor: &mut impl Cursor,
    count: u16,
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<()> {
    let mut names = Vec::new();
    let mut types = Vec::new();
    for i in 1..=count {
        names.push(cursor.col_name(i)?);
        types.push(cursor.col_data_type(i)?);
    }
    sink.columns(names)?;
    sink.temporal_columns(
        types
            .iter()
            .map(|ty| match ty {
                DataType::Date => Some(Temporal::Date),
                DataType::Time { .. } => Some(Temporal::Time),
                DataType::Timestamp { .. } => Some(Temporal::Timestamp),
                DataType::Other { data_type, .. } if data_type.0 == -154 => Some(Temporal::Time),
                DataType::Other { data_type, .. } if data_type.0 == -155 => {
                    Some(Temporal::TimestampWithZone)
                }
                _ => None,
            })
            .collect(),
    );
    let mut wide = vec![];
    let mut bytes = vec![];
    while let Some(mut row) = cursor.next_row()? {
        cancel.check()?;
        let mut cells = Vec::with_capacity(types.len());
        for (i, ty) in (1..=count).zip(&types) {
            use DataType::*;
            let value = match ty {
                Varbinary { .. } | LongVarbinary { .. } | Binary { .. } => {
                    bytes.clear();
                    if row.get_binary(i, &mut bytes)? {
                        Cell::binary(&bytes)
                    } else {
                        Cell::null()
                    }
                }
                _ => {
                    wide.clear();
                    if row.get_wide_text(i, &mut wide)? {
                        let text = String::from_utf16(&wide)?;
                        match ty {
                            Bit => Cell::new(if text == "1" { "t" } else { "f" }, Kind::Bool),
                            Numeric { .. }
                            | Decimal { .. }
                            | Integer
                            | SmallInt
                            | TinyInt
                            | BigInt
                            | Float { .. }
                            | Double
                            | Real => Cell::new(text, Kind::Number),
                            _ => Cell::new(text, Kind::Text),
                        }
                    } else {
                        Cell::null()
                    }
                }
            };
            cells.push(value);
        }
        sink.row(cells)?;
    }
    Ok(())
}

// The internal catalog SQL uses named @P1... parameters, sometimes repeated.
// Only the trusted statement text is quoted. Values remain bound ODBC inputs.
fn parameterized<'a>(sql: &str, types: impl Iterator<Item = &'a str>) -> String {
    let declarations: Vec<_> = types
        .enumerate()
        .map(|(i, ty)| format!("@P{} {ty}", i + 1))
        .collect();
    if declarations.is_empty() {
        return sql.to_owned();
    }
    format!(
        "EXEC sys.sp_executesql N'{}',N'{}'{}",
        sql.replace('\'', "''"),
        declarations.join(","),
        ",?".repeat(declarations.len())
    )
}

fn bind(sql: &edit::Sql) -> Result<(String, Vec<Param>)> {
    let mut params: Vec<Param> = vec![];
    let mut types = Vec::new();
    for cell in &sql.args {
        match cell.kind {
            Kind::Binary => {
                types.push("varbinary(max)");
                params.push(Box::new(edit::bytes(cell)?.into_parameter()));
            }
            Kind::Bool => {
                types.push("bit");
                params.push(Box::new(odbc_api::Bit::from_bool(cell.text == "t")));
            }
            _ => {
                types.push("nvarchar(max)");
                params.push(Box::new(
                    (cell.kind != Kind::Null)
                        .then_some(cell.text.as_str())
                        .into_parameter(),
                ));
            }
        }
    }
    Ok((parameterized(&sql.sql, types.into_iter()), params))
}
impl edit::Transaction for Session {
    fn compare(&mut self, sql: &edit::Sql, original: &[Cell]) -> Result<bool> {
        let (query, params) = bind(sql)?;
        let mut grid = Grid {
            limit: 2,
            ..Default::default()
        };
        self.run(
            &query,
            &params,
            &Cancel::default(),
            &mut grid,
            self.timeout.or(Some(Duration::from_secs(30))),
        )?;
        ensure!(grid.rows.len() <= 1, tr::edit_ambiguous());
        Ok(grid.rows.len() == 1 && grid.rows[0].as_slice() == original)
    }
    fn write(&mut self, sql: &edit::Sql) -> Result<u64> {
        let (query, params) = bind(sql)?;
        self.run(
            &query,
            &params,
            &Cancel::default(),
            &mut Grid::default(),
            self.timeout.or(Some(Duration::from_secs(30))),
        )
    }
}
#[cfg(test)]
mod tests;
