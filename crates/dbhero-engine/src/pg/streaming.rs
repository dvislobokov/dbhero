//! Text-protocol connections for the SQL console and read-only table scans.
use super::*;
use futures_util::TryStreamExt;
use tokio::runtime::Builder;
use tokio_postgres::Client as AsyncClient;

pub(super) async fn connect(
    profile: &Profile,
    mut config: Config,
) -> Result<(AsyncClient, Option<MakeRustlsConnect>)> {
    tracing::debug!(sslmode = profile.mode.name(), "Подключение PostgreSQL");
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

pub(super) fn register<'a>(
    client: &AsyncClient,
    tls: Option<MakeRustlsConnect>,
    cancel: &'a Cancel,
) -> Result<execution::Registration<'a>> {
    let token = client.cancel_token();
    cancel.register(move || {
        if let Ok(rt) = Builder::new_current_thread().enable_all().build() {
            let sent = rt.block_on(async {
                match tls {
                    Some(tls) => token.cancel_query(tls).await,
                    None => token.cancel_query(postgres::NoTls).await,
                }
            });
            if sent.is_err() {
                tracing::warn!("Could not send PostgreSQL cancellation");
            }
        }
    })
}

pub(super) async fn current(client: &AsyncClient) -> Result<Namespace> {
    decode_namespace(client.query_one(CURRENT_NAMESPACE, &[]).await?)
}

// Start with a small sample. Aim for 16 MiB per export round trip, while
// reading each FETCH as a stream in case row sizes change abruptly.
const FIRST_FETCH: usize = 16;
const MAX_FETCH: usize = 512;
const FETCH_BYTES: usize = 16 * 1024 * 1024;

fn next_fetch_size(rows: usize, bytes: usize) -> usize {
    let row_bytes = bytes.div_ceil(rows).max(1);
    (FETCH_BYTES / row_bytes).clamp(1, MAX_FETCH)
}

pub(crate) fn scan(
    src: &Source,
    read: &Read,
    preview: bool,
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<Namespace> {
    let Source::Postgres(profile) = src else {
        bail!(tr::expect_pg())
    };
    let rt = Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async {
        let (mut client, tls) = connect(profile, read_config(profile)).await?;
        let _registration = register(&client, tls, cancel)?;
        let tx = client.build_transaction().read_only(true).start().await?;
        if let Some(schema) = &read.schema {
            tx.query_one(SET_LOCAL_SCHEMA, &[schema]).await?;
        }
        let ns = current(tx.client()).await?;
        ns.check(read)?;
        cancel.check()?;
        let text = read.text();
        let mut select = format!("SELECT * FROM (\n{text}\n) AS db_hero_result");
        if preview {
            select.push_str(&format!(" LIMIT {} OFFSET {}", read.limit + 1, read.offset));
        }
        // Parse a single read-only SELECT and get its types before using text results.
        let statement = tx.prepare(&select).await?;
        ensure!(statement.params().is_empty(), tr::missing_parameters());
        sink.columns(
            statement
                .columns()
                .iter()
                .map(|c| c.name().into())
                .collect(),
        )?;
        if preview {
            sink.temporal_columns(
                statement
                    .columns()
                    .iter()
                    .map(|column| temporal(column.type_()))
                    .collect(),
            );
        }
        let kinds: Vec<_> = statement
            .columns()
            .iter()
            .map(|c| kind(c.type_()))
            .collect();
        cancel.check()?;
        if preview {
            // LIMIT already bounds the page. Stream it in one round trip.
            stream_rows(tx.client(), &select, &kinds, cancel, sink).await?;
        } else {
            // A cursor keeps statement timeouts local to each export batch.
            tx.execute(
                &format!("DECLARE dbhero_rows NO SCROLL CURSOR FOR {select}"),
                &[],
            )
            .await?;
            let mut count = FIRST_FETCH;
            loop {
                cancel.check()?;
                let fetch = format!("FETCH FORWARD {count} FROM dbhero_rows");
                let (rows, bytes) = stream_rows(tx.client(), &fetch, &kinds, cancel, sink).await?;
                if rows < count {
                    break;
                }
                count = next_fetch_size(rows, bytes);
            }
        }
        tx.rollback().await?;
        Ok(ns)
    })
}

async fn stream_rows(
    client: &AsyncClient,
    sql: &str,
    kinds: &[Kind],
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<(usize, usize)> {
    let stream = client.simple_query_raw(sql).await?;
    tokio::pin!(stream);
    let mut fetched = 0;
    let mut bytes = 0;
    while let Some(msg) = stream.try_next().await? {
        if let SimpleQueryMessage::Row(row) = msg {
            cancel.check()?;
            // DataRow header and one length field per column, including NULLs.
            bytes += 7 + 4 * row.len();
            let mut cells = Vec::with_capacity(row.len());
            for (i, &kind) in kinds.iter().enumerate() {
                cells.push(match row.try_get(i)? {
                    Some(value) => {
                        bytes += value.len();
                        Cell::new(value, kind)
                    }
                    None => Cell::null(),
                });
            }
            sink.row(cells)?;
            fetched += 1;
        }
    }
    Ok((fetched, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_size_follows_the_previous_batch_in_bytes() {
        assert_eq!(next_fetch_size(16, 16 * 20), MAX_FETCH);
        assert_eq!(next_fetch_size(16, 16 * 56_000), 299);
        assert_eq!(next_fetch_size(16, 16 * 280_000), 59);
        assert_eq!(next_fetch_size(2, 2 * FETCH_BYTES + 1), 1);
        assert_eq!(next_fetch_size(1, usize::MAX), 1);
    }
}
