//! Table designer write path. These connections are never shared with a SQL
//! console, a catalog refresh or the data grid.
use super::{Engine, Profile, maria, mssql};
use crate::{
    db::create::{Options, Unconfirmed},
    i18n::{self as tr, Language},
};
use anyhow::{Context, Result, ensure};
use mysql::prelude::Queryable;
use std::time::Duration;

mod guard;
#[cfg(test)]
mod tests;

pub(in crate::db) const MS_TYPES: &[&str] = &[
    "int",
    "bigint",
    "tinyint",
    "smallint",
    "decimal(18,2)",
    "numeric(18,2)",
    "money",
    "real",
    "float",
    "bit",
    "char(10)",
    "nchar(10)",
    "varchar(255)",
    "nvarchar(255)",
    "varchar(max)",
    "nvarchar(max)",
    "binary(16)",
    "varbinary(max)",
    "uniqueidentifier",
    "xml",
    "date",
    "time",
    "datetime",
    "datetime2",
    "datetimeoffset",
    "rowversion",
];
pub(in crate::db) const MY_TYPES: &[&str] = &[
    "INT",
    "BIGINT",
    "TINYINT",
    "SMALLINT",
    "MEDIUMINT",
    "INT UNSIGNED",
    "BIGINT UNSIGNED",
    "DECIMAL(18,2)",
    "FLOAT",
    "DOUBLE",
    "BOOLEAN",
    "BIT(1)",
    "CHAR(36)",
    "VARCHAR(255)",
    "TEXT",
    "MEDIUMTEXT",
    "LONGTEXT",
    "BINARY(16)",
    "VARBINARY(255)",
    "BLOB",
    "LONGBLOB",
    "DATE",
    "DATETIME",
    "TIMESTAMP",
    "TIME",
    "YEAR",
];

fn localized(en: &'static str, ru: &'static str) -> &'static str {
    match Language::current() {
        Language::En => en,
        Language::Ru => ru,
    }
}

fn invalid() -> &'static str {
    localized(
        "Invalid table definition for the selected database and schema.",
        "Определение таблицы не подходит для выбранной базы и схемы.",
    )
}

fn wrong_database() -> &'static str {
    localized(
        "The active database changed. Reopen the table designer.",
        "Активная база изменилась. Откройте конструктор таблиц заново.",
    )
}

fn ms_denied() -> &'static str {
    localized(
        "Select a writable database and a schema where you have ALTER permission. You also need CREATE TABLE on the database.",
        "Нужны доступная для записи база, право CREATE TABLE в этой базе и право ALTER на выбранную схему.",
    )
}

fn my_denied() -> &'static str {
    localized(
        "The server denied the table definition. Check CREATE and REFERENCES privileges.",
        "Сервер отклонил создание таблицы. Проверьте права CREATE и REFERENCES.",
    )
}

const MS_PERMISSIONS: &str = "
    SELECT DB_NAME(),
        CASE WHEN DATABASEPROPERTYEX(DB_NAME(), 'Updateability') = N'READ_WRITE'
              AND HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'CREATE TABLE') = 1
              AND EXISTS (
                  SELECT 1 FROM sys.schemas s
                  WHERE s.name = @P1 AND s.name NOT IN (N'sys', N'INFORMATION_SCHEMA')
                    AND HAS_PERMS_BY_NAME(QUOTENAME(s.name), 'SCHEMA', 'ALTER') = 1
              )
             THEN 1 ELSE 0 END";

fn ms_allowed(conn: &mut mssql::Session, database: &str, schema: &str) -> Result<bool> {
    let rows = conn.metadata(MS_PERMISSIONS, &[schema])?;
    let row = rows.first().context(tr::driver_unavailable())?;
    ensure!(
        row.first().is_some_and(|db| db == database),
        wrong_database()
    );
    Ok(row.get(1).is_some_and(|v| v == "1"))
}

type Version = (u16, u16, u16);

// MariaDB may advertise an old MySQL compatibility prefix.
fn release(version: &str) -> Option<Version> {
    let mut parts = version.trim_start_matches("5.5.5-").split(['.', '-']);
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ))
}

fn enforces_checks(engine: Engine, version: Option<Version>) -> bool {
    version
        >= Some(if engine == Engine::Maria {
            (10, 2, 1)
        } else {
            (8, 0, 16)
        })
}

fn mysql_types(engine: Engine, version: Option<Version>) -> Vec<String> {
    let mut types = MY_TYPES.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
    let maria = engine == Engine::Maria;
    if version >= Some(if maria { (10, 2, 7) } else { (5, 7, 8) }) {
        types.push("JSON".into());
    }
    if maria && version >= Some((10, 7, 0)) {
        types.push("UUID".into());
    }
    types
}

impl Profile {
    pub(super) fn mysql_ddl_session(&self) -> Result<(mysql::Conn, Option<Version>)> {
        let duration = self
            .options
            .statement_time()
            .unwrap_or(Duration::from_secs(30));
        let mut conn =
            maria::connect_with_read_timeout(self, Some(duration + Duration::from_secs(2)))?;
        let (database, version): (String, String) = conn
            .query_first_opt("SELECT DATABASE(), VERSION()")?
            .transpose()?
            .context(tr::driver_unavailable())?;
        ensure!(database == self.options.database, wrong_database());
        Ok((conn, release(&version)))
    }

    pub(in crate::db) fn create_options(&self, schema: &str) -> Result<Options> {
        let (can_create, types) = match self.engine {
            Engine::Ms => {
                let mut conn = mssql::Session::for_create(self)?;
                let allowed = ms_allowed(&mut conn, &self.options.database, schema)?;
                (allowed, MS_TYPES.iter().map(|&s| s.to_owned()).collect())
            }
            Engine::Maria | Engine::Mysql => {
                let (_, version) = self.mysql_ddl_session()?;
                // Effective grants may come from roles or cover only a named
                // table. Let the server decide when it sees the actual CREATE.
                (
                    schema == self.options.database,
                    mysql_types(self.engine, version),
                )
            }
        };
        Ok(Options {
            can_create,
            types,
            ..Default::default()
        })
    }

    pub(in crate::db) fn create_table(&self, schema: &str, statements: &[String]) -> Result<()> {
        let checks = guard::validate(self.engine, schema, statements)?;
        match self.engine {
            Engine::Ms => {
                let mut client = mssql::Session::for_create(self)?;
                ensure!(
                    ms_allowed(&mut client, &self.options.database, schema)?,
                    ms_denied()
                );
                transaction(statements, |command| {
                    let result = client.command(command);
                    if command != COMMIT
                        && result
                            .as_ref()
                            .is_err_and(|e| e.is::<tokio::time::error::Elapsed>())
                    {
                        client.cancel_ddl();
                    }
                    result
                })
            }
            Engine::Mysql | Engine::Maria => {
                ensure!(schema == self.options.database, wrong_database());
                let (mut conn, version) = self.mysql_ddl_session()?;
                if checks {
                    // Older servers accepted but silently ignored CHECK.
                    ensure!(
                        enforces_checks(self.engine, version),
                        localized(
                            "CHECK requires MySQL 8.0.16 or MariaDB 10.2.1 or later.",
                            "Для CHECK нужен MySQL 8.0.16 или MariaDB 10.2.1 и новее.",
                        )
                    );
                    if self.engine == Engine::Maria {
                        conn.query_drop("SET SESSION check_constraint_checks = ON")?;
                    }
                }
                conn.query_drop(
                    "SET SESSION lock_wait_timeout=5, SESSION innodb_lock_wait_timeout=5,
                         SESSION foreign_key_checks=1, SESSION unique_checks=1,
                         SESSION sql_mode=CONCAT_WS(',',NULLIF(@@sql_mode,''),'STRICT_ALL_TABLES','NO_ENGINE_SUBSTITUTION')",
                )?;
                // COM_STMT_PREPARE rejects multiple commands. CREATE performs
                // an implicit commit: never retry or attempt to roll it back.
                let ddl = conn
                    .prep(&statements[0])
                    .map_err(|e| mysql_error(e, false))?;
                ensure!(ddl.num_params() == 0, invalid());
                conn.exec_drop(ddl, ()).map_err(|e| mysql_error(e, true))
            }
        }
    }
}

pub(super) fn mysql_error(e: mysql::Error, submitted: bool) -> anyhow::Error {
    match &e {
        mysql::Error::MySqlError(err) if matches!(err.code, 1044 | 1142 | 1143 | 1227) => {
            anyhow::Error::new(e).context(my_denied())
        }
        mysql::Error::MySqlError(err) if matches!(err.code, 1205 | 1969 | 3024) => {
            anyhow::Error::new(e).context(tr::query_timeout())
        }
        // SQLSTATE 40003 means "statement completion unknown". Some proxies
        // report lost connections using a generic HY000 state instead of 08.
        mysql::Error::MySqlError(err)
            if !err.state.starts_with("08")
                && err.state != "40003"
                && !matches!(err.code, 1927 | 2006 | 2013 | 2055) =>
        {
            e.into()
        }
        _ if submitted => anyhow::Error::new(e).context(Unconfirmed),
        _ => e.into(),
    }
}

// SQL Server requires these SET options for filtered indexes and indexes on
// computed columns. Keep the table and every index on the same connection.
pub(super) const BEGIN: &str =
    "SET XACT_ABORT ON; SET IMPLICIT_TRANSACTIONS OFF; SET LOCK_TIMEOUT 5000;
    SET ANSI_NULLS ON; SET ANSI_PADDING ON; SET ANSI_WARNINGS ON; SET ARITHABORT ON;
    SET QUOTED_IDENTIFIER ON; SET CONCAT_NULL_YIELDS_NULL ON; SET NUMERIC_ROUNDABORT OFF;
    BEGIN TRANSACTION;";
const ROLLBACK: &str = "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;";
pub(super) const COMMIT: &str = "COMMIT TRANSACTION;";

pub(super) fn transaction(
    statements: &[String],
    mut command: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    command(BEGIN)?;
    for sql in statements {
        if let Err(error) = command(sql) {
            // XACT_ABORT may already have rolled back. Preserve the actual
            // statement error, even if the server closed the connection.
            let _ = command(ROLLBACK);
            return Err(error);
        }
    }
    match command(COMMIT) {
        Ok(()) => Ok(()),
        Err(e)
            if e.downcast_ref::<tiberius::error::Error>()
                .and_then(|e| e.code())
                .is_some() =>
        {
            let _ = command(ROLLBACK);
            Err(e)
        }
        Err(e) => Err(e.context(Unconfirmed)),
    }
}
