use super::*;
use crate::db::console::{Results, Status};
use futures_util::TryStreamExt;
use tokio::runtime::{Builder, Runtime};
use tokio_postgres::Client as AsyncClient;

pub(in crate::db) struct Console {
    client: AsyncClient,
    rt: Runtime,
    tls: Option<MakeRustlsConnect>,
    selected: Option<String>,
}

impl Console {
    pub(in crate::db) fn open(profile: &Profile) -> Result<(Self, Namespace)> {
        let rt = Builder::new_current_thread().enable_all().build()?;
        let (client, tls) = rt.block_on(connect_console(profile))?;
        let ns = rt.block_on(current(&client))?;
        Ok((
            Self {
                client,
                rt,
                tls,
                selected: None,
            },
            ns,
        ))
    }
    pub(in crate::db) fn closed(&self) -> bool {
        self.client.is_closed()
    }

    fn set_schema(&mut self, read: &Read, status: &mut Status) -> Result<()> {
        if self.selected != read.schema || read.schema_revision != status.schema_revision {
            let client = &self.client;
            status.namespace = self.rt.block_on(async {
                if let Some(schema) = &read.schema {
                    // Check first, so an unavailable schema cannot silently change the path.
                    let ok: bool = client.query_one(
                        "SELECT pg_catalog.has_schema_privilege($1::text,'USAGE')",
                        &[schema],
                    ).await?.try_get(0)?;
                    ensure!(ok, tr::schema_missing(schema));
                    client.query_one(
                        "SELECT pg_catalog.set_config('search_path',pg_catalog.quote_ident($1),false)",
                        &[schema],
                    ).await?;
                } else {
                    client.batch_execute("RESET search_path").await?;
                }
                current(client).await
            })?;
            status.namespace.check(read)?;
            self.selected.clone_from(&read.schema);
            status.schema_revision = read.schema_revision;
        }
        Ok(())
    }

    fn register<'a>(&self, cancel: &'a Cancel) -> Result<execution::Registration<'a>> {
        let tls = self.tls.clone();
        let token = self.client.cancel_token();
        cancel.register(move || {
            if let Ok(rt) = Builder::new_current_thread().enable_all().build() {
                let _ = rt.block_on(async {
                    match tls {
                        Some(tls) => token.cancel_query(tls).await,
                        None => token.cancel_query(postgres::NoTls).await,
                    }
                });
            }
        })
    }

    pub(in crate::db) fn run(
        &mut self,
        read: &Read,
        cancel: &Cancel,
        out: &mut Results,
        status: &mut Status,
    ) -> Result<()> {
        let (ending_transaction, changes_path) = session_effects(read.text());
        // A failed transaction rejects all queries except recovery commands.
        // Apply any new picker choice on the next regular statement.
        if !ending_transaction {
            self.set_schema(read, status)?;
        }
        let _registration = self.register(cancel)?;
        out.namespace = status.namespace.clone();
        let sql = &read.sql;
        self.rt
            .block_on(stream(&self.client, sql, cancel, out, status))?;
        // Keep explicit SET search_path and transaction-local changes visible.
        if changes_path || ending_transaction && !status.transaction {
            status.namespace = self.rt.block_on(current(&self.client))?;
            out.namespace = status.namespace.clone();
        }
        Ok(())
    }

    pub(in crate::db) fn plan(
        &mut self,
        read: &Read,
        analyze: bool,
        cancel: &Cancel,
        status: &mut Status,
    ) -> Result<serde_json::Value> {
        self.set_schema(read, status)?;
        let _registration = self.register(cancel)?;
        let client = &self.client;
        self.rt.block_on(async {
            let sql = read.text();
            cancel.check()?;
            let options = if analyze {
                "ANALYZE, BUFFERS, FORMAT JSON"
            } else {
                "FORMAT JSON"
            };
            let row = client
                .query_one(&format!("EXPLAIN ({options}) {sql}"), &[])
                .await?;
            Ok(row.try_get(0)?)
        })
    }
}

async fn connect_console(profile: &Profile) -> Result<(AsyncClient, Option<MakeRustlsConnect>)> {
    let mut config = profile.config.clone();
    if matches!(profile.mode, Mode::Disable | Mode::Allow) {
        match config
            .ssl_mode(SslMode::Disable)
            .connect(postgres::NoTls)
            .await
        {
            Ok((client, driver)) => {
                tokio::spawn(driver);
                return Ok((client, None));
            }
            Err(err)
                if profile.mode == Mode::Allow
                    && err.code().is_some_and(|c| c.code() == "28000") => {}
            Err(err) => return Err(err.into()),
        }
    }
    let tls = profile.connector.clone().context(tr::missing_tls())?;
    config.ssl_mode(if profile.mode == Mode::Prefer {
        SslMode::Prefer
    } else {
        SslMode::Require
    });
    let (client, driver) = config.connect(tls.clone()).await?;
    tokio::spawn(driver);
    Ok((client, Some(tls)))
}

async fn current(client: &AsyncClient) -> Result<Namespace> {
    let row = client
        .query_one(
            "SELECT pg_catalog.current_database()::text,pg_catalog.current_schema()::text,
        pg_catalog.current_setting('search_path'),pg_catalog.current_schemas(true)::text[]",
            &[],
        )
        .await?;
    Ok(Namespace {
        database: row.try_get(0)?,
        current: row.try_get(1)?,
        configured: row.try_get(2)?,
        path: row.try_get(3)?,
    })
}

// Avoid injecting a SELECT after arbitrary SET commands. In particular a
// transaction can still set its isolation level until the first query.
fn session_effects(sql: &str) -> (bool, bool) {
    let tokens = crate::editor::context::tokenize(sql, 0, crate::editor::Dialect::Pg, true)
        .unwrap_or_default();
    let mut words = tokens.iter().map(|t| t.key.as_str()).filter(|w| *w != ";");
    match words.next() {
        Some("ROLLBACK" | "COMMIT" | "END" | "ABORT") => (true, false),
        Some("DISCARD") => (false, words.next() == Some("ALL")),
        Some("SET" | "RESET") => {
            let mut setting = words.next();
            if matches!(setting, Some("LOCAL" | "SESSION")) {
                setting = words.next();
            }
            (
                false,
                matches!(
                    setting,
                    Some("SEARCH_PATH" | "SCHEMA" | "ROLE" | "AUTHORIZATION" | "ALL")
                ),
            )
        }
        _ => (false, false),
    }
}

async fn stream(
    client: &AsyncClient,
    sql: &str,
    cancel: &Cancel,
    out: &mut Results,
    status: &mut Status,
) -> Result<()> {
    // Let PostgreSQL parse the original SQL. Each result describes its own
    // columns, including statements that depend on earlier commands in a batch.
    let mut kinds = Vec::new();
    let mut binary_copy = false;
    cancel.check()?;
    let stream = client.simple_query_raw(sql).await?;
    tokio::pin!(stream);
    let mut error = None;
    loop {
        let message = match stream.try_next().await {
            Ok(Some(message)) => message,
            Ok(None) => break,
            // A server error is followed by ReadyForQuery. Consume it to
            // distinguish a failed open transaction from an automatic rollback.
            Err(e) if e.as_db_error().is_some() && error.is_none() => {
                error = Some(e);
                continue;
            }
            Err(e) => return Err(error.unwrap_or(e).into()),
        };
        if matches!(message, SimpleQueryMessage::CopyIn) {
            // The console has no stdin data stream. End COPY explicitly so a
            // subsequent user command cannot be consumed as input.
            client.reject_copy_in("No input stream for COPY FROM STDIN")?;
            continue;
        }
        cancel.check()?;
        match message {
            SimpleQueryMessage::CopyOut { binary } => {
                binary_copy = binary;
                out.columns(vec!["COPY".into()])?;
            }
            SimpleQueryMessage::CopyData(bytes) => {
                let cell = match std::str::from_utf8(&bytes) {
                    Ok(text) if !binary_copy => {
                        Cell::new(text.strip_suffix('\n').unwrap_or(text), Kind::Text)
                    }
                    _ => Cell::binary(&bytes),
                };
                out.row(vec![cell])?;
            }
            SimpleQueryMessage::RowDescription(fields) => {
                out.columns(fields.iter().map(|f| f.name().into()).collect())?;
                kinds.clear();
                let mut temporal = Vec::with_capacity(fields.len());
                for field in fields.iter() {
                    let ty = postgres::types::Type::from_oid(field.type_oid());
                    kinds.push(ty.as_ref().map_or(Kind::Text, super::kind));
                    temporal.push(ty.as_ref().and_then(super::temporal));
                }
                out.temporal_columns(temporal);
            }
            SimpleQueryMessage::Row(row) => {
                let mut cells = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    let kind = kinds.get(i).copied().unwrap_or(Kind::Text);
                    cells.push(match row.try_get(i)? {
                        Some(value) => Cell::new(value, kind),
                        None => Cell::null(),
                    });
                }
                out.row(cells)?;
            }
            SimpleQueryMessage::CommandComplete(n) => out.affected(n),
            _ => {}
        }
    }
    if let Some(state) = stream.transaction_status() {
        status.transaction = matches!(state, b'T' | b'E');
    }
    if let Some(error) = error {
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "Requires the isolated PostgreSQL fixture without SELECT on pg_class"]
fn restricted_object_catalog() -> Result<()> {
    let source = crate::db::lab::postgres()?;
    let cancel = Cancel::default();
    let catalog = crate::catalog::Prepared::open(&source, &cancel)?;
    assert!(catalog.state.refresh_error.is_some());
    assert!(catalog.tables.is_empty());
    assert_eq!(catalog.state.namespace.database, source.label());
    let session = crate::db::console::Session::default();
    let run = |sql: &str| session.execute(&source, &sql.into(), &cancel);
    assert_eq!(run("SELECT 41+1")?[0].rows[0][0], "42");
    let mut scoped: Read = "SELECT current_schema()".into();
    scoped.schema = Some("public".into());
    assert_eq!(
        session.execute(&source, &scoped, &cancel)?[0].rows[0][0],
        "public"
    );
    let error = run("SELECT * FROM pg_catalog.pg_class").unwrap_err();
    let code = error.downcast_ref::<postgres::Error>().unwrap().code();
    assert_eq!(
        code,
        Some(&postgres::error::SqlState::INSUFFICIENT_PRIVILEGE)
    );
    assert_eq!(run("SELECT 2")?[0].rows[0][0], "2");
    Ok(())
}
