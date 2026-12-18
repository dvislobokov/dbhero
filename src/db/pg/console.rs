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
                        "SELECT EXISTS(SELECT FROM pg_catalog.pg_namespace WHERE nspname::text=$1 AND pg_catalog.has_schema_privilege(oid,'USAGE'))",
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
        let command = read
            .text()
            .split_ascii_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let ending_transaction =
            matches!(command.as_str(), "ROLLBACK" | "COMMIT" | "END" | "ABORT");
        // A failed transaction rejects all queries except recovery commands.
        // Apply any new picker choice on the next regular statement.
        if !ending_transaction {
            self.set_schema(read, status)?;
        }
        let _registration = self.register(cancel)?;
        out.namespace = status.namespace.clone();
        let sql = &read.sql;
        self.rt.block_on(stream(&self.client, sql, cancel, out))?;
        status.observe(sql, crate::editor::Dialect::Pg);
        // Keep explicit SET search_path and transaction-local changes visible.
        if ending_transaction || matches!(command.as_str(), "SET" | "RESET" | "DISCARD") {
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
            let check = client
                .prepare(&format!("SELECT * FROM (\n{sql}\n) AS db_hero_check"))
                .await?;
            ensure!(check.params().is_empty(), tr::missing_parameters());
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

async fn stream(client: &AsyncClient, sql: &str, cancel: &Cancel, out: &mut Results) -> Result<()> {
    // Describe without executing. Simple-query text then preserves server
    // formatting even for extension types without a Rust binary decoder.
    let statement = client.prepare(sql).await?;
    ensure!(statement.params().is_empty(), tr::missing_parameters());
    let columns = statement.columns();
    cancel.check()?;
    let stream = client.simple_query_raw(sql).await?;
    tokio::pin!(stream);
    while let Some(message) = stream.try_next().await? {
        cancel.check()?;
        match message {
            SimpleQueryMessage::RowDescription(fields) => {
                out.columns(fields.iter().map(|f| f.name().into()).collect())?;
                out.temporal_columns(
                    columns
                        .iter()
                        .map(|col| super::temporal(col.type_()))
                        .collect(),
                );
            }
            SimpleQueryMessage::Row(row) => {
                let mut cells = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    let kind = columns
                        .get(i)
                        .map_or(Kind::Text, |col| super::kind(col.type_()));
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
    Ok(())
}
