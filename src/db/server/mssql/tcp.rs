use super::*;
use futures_util::TryStreamExt;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, QueryItem, Row, ToSql};
use tokio::{
    net::TcpStream,
    runtime::{Builder, Runtime},
    time::timeout,
};
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

type Tds = Client<Compat<TcpStream>>;

#[derive(Debug)]
pub(super) struct Interrupted(&'static str);
impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Interrupted {}

pub(in crate::db::server) struct Session {
    client: Tds,
    rt: Runtime,
    pub(super) timeout: Option<Duration>,
}

impl Session {
    pub(super) fn in_transaction(&self) -> bool {
        self.client.in_transaction()
    }

    // Send user text as a TDS SQL batch. RPC/sp_executesql would scope
    // temporary tables and SET options to a nested execution context.
    pub(super) fn batch(
        &mut self,
        sql: &str,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        cancel.check()?;
        self.rt.block_on(async {
            let deadline = async {
                if let Some(limit) = self.timeout {
                    tokio::time::sleep(limit).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            let reason = tokio::select! {
                result = batch(&mut self.client, sql, sink) => return result,
                _ = cancel.cancelled() => tr::query_cancelled(),
                _ = deadline => tr::query_timeout(),
            };
            // Only reuse a TDS session after the server acknowledges ATTENTION.
            match timeout(Duration::from_secs(2), self.client.cancel_query()).await {
                Ok(Ok(())) => Err(Interrupted(reason).into()),
                // A server error here does not acknowledge the interrupt.
                // Keep it distinct from a normal, recoverable statement error.
                Ok(Err(err)) => bail!("{reason} · {err}"),
                Err(err) => bail!("{reason} · {err}"),
            }
        })
    }

    pub(super) fn open(profile: &Profile, read_only: bool) -> Result<Self> {
        let o = &profile.options;
        let mut config = Config::new();
        config.host(&o.host);
        config.port(o.port);
        if !o.database.is_empty() {
            config.database(&o.database);
        }
        config.application_name("DB Hero");
        config.readonly(read_only);
        if o.windows_auth {
            #[cfg(windows)]
            config.authentication(AuthMethod::Integrated);
            #[cfg(not(windows))]
            bail!(tr::ms_windows_only());
        } else {
            config.authentication(AuthMethod::sql_server(
                profile.user.as_str(),
                profile.password.as_str(),
            ));
        }
        config.encryption(if o.tls == Tls::Disable {
            EncryptionLevel::Off
        } else {
            EncryptionLevel::Required
        });
        if o.tls == Tls::Require {
            config.trust_cert();
        }
        if let Some(path) = &o.ca {
            config.trust_cert_ca(path.to_str().context(tr::read_cert())?);
        }
        let rt = Builder::new_current_thread().enable_all().build()?;
        let client = rt.block_on(async {
            timeout(o.connect_time(), async {
                let stream = TcpStream::connect((o.host.as_str(), o.port)).await?;
                stream.set_nodelay(true)?;
                let client = Client::connect(config, stream.compat_write()).await?;
                Ok::<_, anyhow::Error>(client)
            })
            .await
            .context(tr::query_timeout())?
        })?;
        Ok(Self {
            client,
            rt,
            timeout: o.statement_time(),
        })
    }

    pub(super) fn cancel_ddl(&mut self) {
        self.rt.block_on(async {
            let _ = timeout(Duration::from_secs(2), self.client.cancel_query()).await;
        });
    }

    pub(super) fn metadata_cancel(
        &mut self,
        sql: &str,
        values: &[&str],
        cancel: &Cancel,
    ) -> Result<Vec<Vec<String>>> {
        cancel.check()?;
        self.rt.block_on(async {
            let params: Vec<&dyn ToSql> = values.iter().map(|s| s as &dyn ToSql).collect();
            let query = async {
                let rows = self
                    .client
                    .query(sql, &params)
                    .await?
                    .into_first_result()
                    .await?;
                rows.into_iter()
                    .map(|row| {
                        Ok(cells(&row)?
                            .into_iter()
                            .map(|c| {
                                if c.kind == Kind::Null {
                                    String::new()
                                } else {
                                    c.text
                                }
                            })
                            .collect())
                    })
                    .collect::<Result<Vec<_>>>()
            };
            let timeout_limit = self.timeout;
            tokio::select! {
                result = async {
                    match timeout_limit {
                        Some(limit) => timeout(limit, query).await.context(tr::query_timeout())?,
                        None => query.await,
                    }
                } => return result,
                _ = cancel.cancelled() => {}
            }
            // Catalog requests own a short-lived connection; never reuse it on cancellation.
            let _ = timeout(Duration::from_secs(2), self.client.cancel_query()).await;
            bail!(tr::query_cancelled())
        })
    }
}

async fn batch(client: &mut Tds, sql: &str, sink: &mut dyn RowSink) -> Result<()> {
    let mut stream = client.simple_query(sql).await?;
    while let Some(item) = stream.try_next().await? {
        match item {
            QueryItem::Metadata(meta) => {
                sink.columns(meta.columns().iter().map(|c| c.name().to_owned()).collect())?;
                sink.temporal_columns(temporal_types(meta.columns()));
            }
            QueryItem::Row(row) => sink.row(cells(&row)?)?,
        }
    }
    if let Some(count) = stream.reported_rows() {
        sink.affected(count);
    }
    Ok(())
}

fn temporal_types(columns: &[tiberius::Column]) -> Vec<Option<Temporal>> {
    use tiberius::ColumnType::*;
    columns
        .iter()
        .map(|column| match column.column_type() {
            Daten => Some(Temporal::Date),
            Timen => Some(Temporal::Time),
            Datetime | Datetime2 | Datetimen | Datetime4 => Some(Temporal::Timestamp),
            DatetimeOffsetn => Some(Temporal::TimestampWithZone),
            _ => None,
        })
        .collect()
}

fn cells(row: &Row) -> Result<Vec<Cell>> {
    use ColumnData::*;
    let mut out = Vec::with_capacity(row.len());
    for (i, (_, data)) in row.cells().enumerate() {
        let cell = match data {
            U8(Some(n)) => Cell::new(n.to_string(), Kind::Number),
            I16(Some(n)) => Cell::new(n.to_string(), Kind::Number),
            I32(Some(n)) => Cell::new(n.to_string(), Kind::Number),
            I64(Some(n)) => Cell::new(n.to_string(), Kind::Number),
            F32(Some(n)) => Cell::new(n.to_string(), Kind::Number),
            F64(Some(n)) => Cell::new(n.to_string(), Kind::Number),
            Numeric(Some(n)) => Cell::new(n.to_string(), Kind::Number),
            Bit(Some(n)) => Cell::new(if *n { "t" } else { "f" }, Kind::Bool),
            String(Some(s)) => Cell::new(s.as_ref(), Kind::Text),
            Guid(Some(v)) => Cell::new(v.to_string(), Kind::Text),
            Xml(Some(v)) => Cell::new(v.to_string(), Kind::Text),
            Binary(Some(b)) => Cell::binary(b),
            DateTime(Some(_)) | DateTime2(Some(_)) | SmallDateTime(Some(_)) => {
                temporal(row.try_get::<chrono::NaiveDateTime, _>(i)?)
            }
            Date(Some(_)) => temporal(row.try_get::<chrono::NaiveDate, _>(i)?),
            Time(Some(_)) => temporal(row.try_get::<chrono::NaiveTime, _>(i)?),
            DateTimeOffset(Some(_)) => {
                temporal(row.try_get::<chrono::DateTime<chrono::FixedOffset>, _>(i)?)
            }
            _ => Cell::null(),
        };
        out.push(cell);
    }
    Ok(out)
}

fn temporal(value: Option<impl ToString>) -> Cell {
    value.map_or_else(Cell::null, |v| Cell::new(v.to_string(), Kind::Text))
}

fn bound(sql: &edit::Sql) -> Result<tiberius::Query<'_>> {
    let mut query = tiberius::Query::new(sql.sql.as_str());
    for cell in &sql.args {
        match cell.kind {
            Kind::Null => query.bind(None::<&str>),
            Kind::Binary => query.bind(edit::bytes(cell)?),
            Kind::Bool => query.bind(cell.text == "t"),
            _ => query.bind(cell.text.as_str()),
        }
    }
    Ok(query)
}
impl Session {
    pub(super) fn command(&mut self, sql: &str) -> Result<()> {
        let limit = self.timeout.unwrap_or(Duration::from_secs(30));
        self.rt.block_on(async {
            timeout(limit, async {
                self.client.simple_query(sql).await?.into_results().await
            })
            .await
            .context(tr::query_timeout())??;
            Ok(())
        })
    }
}
impl edit::Transaction for Session {
    fn compare(&mut self, sql: &edit::Sql, original: &[Cell]) -> Result<bool> {
        let limit = self.timeout.unwrap_or(Duration::from_secs(30));
        let query = bound(sql)?;
        self.rt.block_on(async {
            let rows = timeout(limit, async {
                query
                    .query(&mut self.client)
                    .await?
                    .into_first_result()
                    .await
            })
            .await
            .context(tr::query_timeout())??;
            ensure!(rows.len() <= 1, tr::edit_ambiguous());
            Ok(rows.len() == 1 && cells(&rows[0])? == original)
        })
    }
    fn write(&mut self, sql: &edit::Sql) -> Result<u64> {
        let limit = self.timeout.unwrap_or(Duration::from_secs(30));
        let query = bound(sql)?;
        self.rt.block_on(async {
            let result = timeout(limit, query.execute(&mut self.client))
                .await
                .context(tr::query_timeout())??;
            Ok(result.total())
        })
    }
}
