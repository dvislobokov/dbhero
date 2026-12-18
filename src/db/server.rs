//! Network SQL drivers. Catalog and grid operations are isolated from the
//! persistent connection of each console.
use super::*;
use crate::editor::Dialect;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use zeroize::Zeroizing;

mod access;
mod alter;
mod console;
pub(super) use console::Console;
mod create;
mod diagram;
mod maria;
mod metadata;
mod ms_script;
mod mssql;
pub(super) use create::{MS_TYPES, MY_TYPES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Mysql,
    Ms,
    Maria,
}

impl Engine {
    pub fn from_id(id: usize) -> Option<Self> {
        match id {
            3 => Some(Self::Mysql),
            4 => Some(Self::Ms),
            6 => Some(Self::Maria),
            _ => None,
        }
    }
    pub fn id(self) -> usize {
        match self {
            Self::Mysql => 3,
            Self::Ms => 4,
            Self::Maria => 6,
        }
    }
    pub fn dialect(self) -> Dialect {
        match self {
            Self::Mysql => Dialect::Mysql,
            Self::Ms => Dialect::Ms,
            Self::Maria => Dialect::Maria,
        }
    }
    pub fn port(self) -> u16 {
        if self == Self::Ms { 1433 } else { 3306 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tls {
    VerifyFull,
    Require,
    Disable,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub tls: Tls,
    pub ca: Option<PathBuf>,
    pub connect_timeout: u32,
    pub statement_timeout: u32,
    // Omit defaults to preserve the fingerprint of profiles already in the keychain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub windows_auth: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared_memory: bool,
}

pub struct Profile {
    pub engine: Engine,
    pub options: Options,
    user: Zeroizing<String>,
    password: Zeroizing<String>,
}

impl Options {
    pub fn prepare(&self, engine: Engine, user: &str, password: &str) -> Result<Source> {
        super::tls::init();
        let ms = engine == Engine::Ms;
        if self.windows_auth || self.shared_memory {
            ensure!(ms && cfg!(windows), tr::ms_windows_only());
        }
        ensure!(
            !self.host.is_empty()
                && (self.windows_auth || !user.is_empty())
                && (ms || !self.database.is_empty()),
            if ms {
                tr::ms_required()
            } else {
                tr::required_fields()
            }
        );
        ensure!(self.port > 0, tr::port_range());
        ensure!(self.connect_timeout > 0, tr::timeout_positive());
        ensure!(
            self.tls == Tls::VerifyFull || self.ca.is_none(),
            tr::invalid_server_tls()
        );
        let (user, password) = if self.windows_auth {
            ("", "")
        } else {
            (user, password)
        };
        let mut profile = Profile {
            engine,
            options: self.clone(),
            user: Zeroizing::new(user.to_owned()),
            password: Zeroizing::new(password.to_owned()),
        };
        if ms && self.database.is_empty() {
            // Resolve the login default once. Reconnects, history and catalog
            // operations must all point at the same database as this console.
            let database = profile.connect()?.namespace()?.database;
            ensure!(!database.is_empty(), tr::context_changed());
            profile.options.database = database;
        }
        Ok(Source::Server(Arc::new(profile)))
    }
    pub(super) fn connect_time(&self) -> Duration {
        Duration::from_secs(self.connect_timeout.into())
    }
    pub(super) fn statement_time(&self) -> Option<Duration> {
        (self.statement_timeout > 0).then(|| Duration::from_millis(self.statement_timeout.into()))
    }
}

enum Session {
    My(mysql::Conn),
    Ms(mssql::Session),
}

impl Profile {
    pub(super) fn in_database(&self, database: &str) -> Result<Source> {
        let mut options = self.options.clone();
        options.database = database.to_owned();
        options.prepare(self.engine, &self.user, &self.password)
    }
    pub fn endpoint(&self) -> String {
        if self.options.shared_memory {
            return format!("lpc:{}", self.options.host);
        }
        format!("{}:{}", self.options.host, self.options.port)
    }
    pub fn hash_source(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        for value in [
            self.engine.dialect().label(),
            &self.endpoint(),
            &self.options.database,
            self.user.as_str(),
        ] {
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value);
        }
    }
    fn connect(&self) -> Result<Session> {
        if self.engine == Engine::Ms {
            Ok(Session::Ms(mssql::Session::connect(self)?))
        } else {
            Ok(Session::My(maria::connect(self)?))
        }
    }
    pub fn check(&self) -> Result<String> {
        let mut session = self.connect()?;
        let (sql, extra) = if self.engine == Engine::Ms {
            (
                "SELECT CONVERT(nvarchar(128),SERVERPROPERTY('ProductVersion')), DB_NAME()",
                String::new(),
            )
        } else {
            let tls = session.meta("SHOW SESSION STATUS LIKE 'Ssl_cipher'", &[])?;
            let cipher = tls
                .first()
                .and_then(|r| r.get(1))
                .filter(|s| !s.is_empty())
                .map(|s| format!(" · {s}"))
                .unwrap_or_default();
            ("SELECT VERSION(), DATABASE()", cipher)
        };
        let row = session
            .meta(sql, &[])?
            .into_iter()
            .next()
            .context(tr::driver_unavailable())?;
        Ok(format!(
            "{} {} · {}{extra}",
            self.engine.dialect().label(),
            row[0],
            row[1]
        ))
    }
    pub(super) fn scan(
        self: &Arc<Self>,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace> {
        ensure!(read.schema.is_none(), tr::no_schema_change());
        validate(&read.sql, self.engine)?;
        let mut session = self.connect()?;
        cancel.check()?;
        let namespace = session.namespace()?;
        ensure!(
            namespace.database == self.options.database,
            tr::context_changed()
        );
        namespace.check(read)?;
        match session {
            Session::Ms(mut sql) => sql.scan(read, preview, cancel, sink)?,
            Session::My(mut conn) => maria::scan(self, &mut conn, read, preview, cancel, sink)?,
        }
        Ok(namespace)
    }
}
impl Session {
    // All statements here are fixed catalog SQL. Names are bound values.
    fn meta(&mut self, sql: &str, params: &[&str]) -> Result<Vec<Vec<String>>> {
        match self {
            Self::My(conn) => maria::metadata(conn, sql, params),
            Self::Ms(client) => client.metadata(sql, params),
        }
    }
    fn namespace(&mut self) -> Result<Namespace> {
        let ms = matches!(self, Self::Ms(_));
        let sql = if ms {
            "SELECT DB_NAME(),SCHEMA_NAME()"
        } else {
            "SELECT DATABASE(),DATABASE()"
        };
        let row = self
            .meta(sql, &[])?
            .into_iter()
            .next()
            .context(tr::driver_unavailable())?;
        let mut ns = Namespace::fixed(row[0].clone(), row[1].clone());
        if ms && !ns.path[0].eq_ignore_ascii_case("dbo") {
            ns.path.push("dbo".into());
        }
        Ok(ns)
    }
}

// Only the repeatable, *non-console* table preview / export path comes here.
// The console is executed once on its own connection and pages captured rows.
fn validate(sql: &str, engine: Engine) -> Result<()> {
    use sqlparser::{
        ast::Statement,
        dialect::{Dialect as SqlDialect, MsSqlDialect, MySqlDialect},
        parser::Parser,
        tokenizer::{Token, Tokenizer},
    };
    let dialect: &dyn SqlDialect = if engine == Engine::Ms {
        &MsSqlDialect {}
    } else {
        &MySqlDialect {}
    };
    // MySQL/MariaDB executable comments may hide a different server statement.
    if engine != Engine::Ms {
        ensure!(
            !sql.contains("/*!") && !sql.to_ascii_uppercase().contains("/*M!"),
            tr::blocked_sql()
        );
    }
    let statements = Parser::parse_sql(dialect, sql).context(tr::blocked_sql())?;
    ensure!(
        matches!(statements.as_slice(), [Statement::Query(_)]),
        tr::blocked_sql()
    );
    for token in Tokenizer::new(dialect, sql).tokenize()? {
        if let Token::Word(word) = token
            && word.quote_style.is_none()
        {
            ensure!(
                !matches!(
                    word.value.to_ascii_uppercase().as_str(),
                    "INTO"
                        | "DELETE"
                        | "UPDATE"
                        | "INSERT"
                        | "MERGE"
                        | "EXEC"
                        | "EXECUTE"
                        | "CALL"
                        | "OPENROWSET"
                        | "OPENDATASOURCE"
                        | "OPENQUERY"
                        | "LOAD_FILE"
                        | "OUTFILE"
                        | "DUMPFILE"
                ),
                tr::blocked_sql()
            );
        }
    }
    Ok(())
}

// Exercise TDS ATTENTION without tying up CPU or requiring a test procedure.
#[cfg(test)]
pub(super) fn cancel_wait(profile: &Profile) -> Result<()> {
    let Session::Ms(mut connection) = profile.connect()? else {
        unreachable!()
    };
    let cancel = Cancel::default();
    let other = cancel.clone();
    let delayed = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(650));
        other.request();
    });
    let started = Instant::now();
    let result = connection.scan(
        &"WAITFOR DELAY '00:00:10'; SELECT 1".into(),
        true,
        &cancel,
        &mut Grid::default(),
    );
    delayed.join().unwrap();
    let error = result.unwrap_err();
    ensure!(error.to_string() == tr::query_cancelled(), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(5));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_previews_reject_user_batches() {
        for e in [Engine::Maria, Engine::Mysql, Engine::Ms] {
            for sql in [
                "UPDATE t SET x=1",
                "SELECT 1; DELETE FROM t",
                "SELECT * INTO t FROM src",
                "WITH q AS (SELECT 2 AS x) DELETE FROM t",
                "EXEC foo",
            ] {
                assert!(validate(sql, e).is_err(), "{sql}");
            }
            validate(
                "WITH q AS (SELECT 'DELETE;SELECT' AS x) SELECT x FROM q;",
                e,
            )
            .unwrap();
        }
        validate("SELECT TOP (2) [into] FROM [dbo].[x]", Engine::Ms).unwrap();
        assert!(validate("SELECT 1 /*!50000 INTO OUTFILE 'x' */", Engine::Mysql).is_err());
    }
}
