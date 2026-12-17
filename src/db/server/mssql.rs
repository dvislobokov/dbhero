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

pub(super) struct Session {
    client: Tds,
    rt: Runtime,
    timeout: Option<Duration>,
}

impl Session {
    pub fn connect(profile: &Profile) -> Result<Self> {
        Self::open(profile, true)
    }
    pub(super) fn open(profile: &Profile, read_only: bool) -> Result<Self> {
        let o = &profile.options;
        let mut config = Config::new();
        config.host(&o.host);
        config.port(o.port);
        config.database(&o.database);
        config.application_name("DB Hero");
        config.readonly(read_only);
        config.authentication(AuthMethod::sql_server(
            profile.user.as_str(),
            profile.password.as_str(),
        ));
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

    // DDL permission checks and commands must use the same writable replica.
    pub(super) fn for_create(profile: &Profile) -> Result<Self> {
        let mut client = Self::open(profile, false)?;
        client.timeout.get_or_insert(Duration::from_secs(30));
        Ok(client)
    }

    pub(super) fn cancel_ddl(&mut self) {
        self.rt.block_on(async {
            let _ = timeout(Duration::from_secs(2), self.client.cancel_query()).await;
        });
    }

    pub fn metadata(&mut self, sql: &str, values: &[&str]) -> Result<Vec<Vec<String>>> {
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
            match self.timeout {
                Some(limit) => timeout(limit, query).await.context(tr::query_timeout())?,
                None => query.await,
            }
        })
    }

    pub fn scan(
        &mut self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        self.rt.block_on(async {
            let deadline = async {
                if let Some(limit) = self.timeout {
                    tokio::time::sleep(limit).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            let reason = tokio::select! {
                result=stream(&mut self.client,read,preview,cancel,sink)=>return result,
                _=cancel.cancelled()=>tr::query_cancelled(),
                _=deadline=>tr::query_timeout(),
            };
            // Drop the borrowed stream before sending ATTENTION on this connection.
            let _ = timeout(Duration::from_secs(2), self.client.cancel_query()).await;
            bail!(reason)
        })
    }
}

async fn stream(
    client: &mut Tds,
    read: &Read,
    preview: bool,
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<()> {
    let count = if preview && read.browse.is_none() {
        i32::try_from(read.end()?).context(tr::invalid_page())?
    } else {
        0
    };
    client
        .simple_query(format!(
            "SET NOCOUNT ON; SET ROWCOUNT {count}; BEGIN TRANSACTION;"
        ))
        .await?
        .into_results()
        .await?;
    cancel.check()?;
    // Table reads are generated with ORDER BY. For arbitrary T-SQL, preserve TOP,
    // CTEs and duplicate/unnamed fields by limiting the stream with ROWCOUNT.
    let sql = if preview && read.browse.is_some() {
        format!(
            "{} OFFSET {} ROWS FETCH NEXT {} ROWS ONLY",
            read.text(),
            read.offset,
            read.limit + 1
        )
    } else {
        read.text().to_owned()
    };
    let mut result = client.simple_query(sql).await?;
    let mut skip = if preview && read.browse.is_none() {
        read.offset
    } else {
        0
    };
    let mut received = false;
    while let Some(item) = result.try_next().await? {
        match item {
            QueryItem::Metadata(meta) => {
                ensure!(!received, tr::one_statement());
                sink.columns(meta.columns().iter().map(|c| c.name().to_owned()).collect())?;
                if preview {
                    use tiberius::ColumnType::*;
                    sink.temporal_columns(
                        meta.columns()
                            .iter()
                            .map(|column| match column.column_type() {
                                Daten => Some(Temporal::Date),
                                Timen => Some(Temporal::Time),
                                Datetime | Datetime2 | Datetimen | Datetime4 => {
                                    Some(Temporal::Timestamp)
                                }
                                DatetimeOffsetn => Some(Temporal::TimestampWithZone),
                                _ => None,
                            })
                            .collect(),
                    );
                }
                received = true;
            }
            QueryItem::Row(_) if skip > 0 => skip -= 1,
            QueryItem::Row(row) => sink.row(cells(&row)?)?,
        }
    }
    drop(result);
    client
        .simple_query("ROLLBACK TRANSACTION")
        .await?
        .into_results()
        .await?;
    ensure!(received, tr::one_statement());
    Ok(())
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
