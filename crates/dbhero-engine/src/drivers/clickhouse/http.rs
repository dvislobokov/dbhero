//! The URL contains no SQL or credentials. Each statement is sent once. A
//! cancelled request gets its own control query, outside the locked session.
use super::*;
use reqwest::{Client as Http, RequestBuilder, Response, Url};
use serde_json::Value;
use tokio::runtime::Runtime;

const FORMAT: &str = "JSONCompactEachRowWithNamesAndTypes";
const ERROR_LIMIT: usize = 16 * 1024;

pub(super) struct Transport {
    http: Http,
    url: Url,
    rt: Runtime,
    session: Option<String>,
    pub closed: bool,
}

impl Transport {
    pub fn new(p: &Profile) -> Result<Self> {
        let options = &p.options;
        let tls = options.tls != Tls::Disable;
        let protocol = if tls { "https" } else { "http" };
        let url = Url::parse(&format!("{protocol}://{}/", p.endpoint()))?;
        ensure!(
            url.has_host() && url.username().is_empty() && url.password().is_none(),
            tr::required_fields()
        );
        let mut builder = Http::builder()
            .use_rustls_tls()
            .https_only(tls)
            .no_proxy()
            .redirect_policy(reqwest::redirect::Policy::none())
            .connect_timeout(options.connect_time())
            .user_agent(concat!("DB-Hero/", env!("CARGO_PKG_VERSION")))
            .danger_accept_invalid_certs(options.tls == Tls::Require);
        if let Some(path) = &options.ca {
            let certs = reqwest::Certificate::from_pem_bundle(&std::fs::read(path)?)?;
            ensure!(!certs.is_empty(), tr::invalid_server_tls());
            builder = builder.tls_built_in_root_certs(false);
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        Ok(Self {
            http: builder.build()?,
            url,
            rt: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
            session: None,
            closed: false,
        })
    }

    fn post(&self, p: &Profile) -> RequestBuilder {
        self.http
            .post(self.url.clone())
            .basic_auth(p.user.as_str(), Some(p.password.as_str()))
            .header(reqwest::header::CONTENT_TYPE, "text/plain; charset=utf-8")
    }

    pub fn close(&mut self, p: &Profile) {
        if self.closed || std::thread::panicking() {
            return;
        }
        let Some(id) = self.session.take() else {
            return;
        };
        // Runs on the console worker. Release temporary tables now instead
        // of retaining them until the server's idle timeout.
        let request = self
            .post(p)
            .timeout(Duration::from_secs(2))
            .query(&[
                ("session_id", id.as_str()),
                ("session_check", "1"),
                ("close_session", "1"),
            ])
            .body("SELECT 1");
        let _ = self
            .rt
            .block_on(async { request.send().await?.bytes().await });
    }

    pub fn execute(
        &mut self,
        p: &Profile,
        sql: &str,
        mode: Request,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        cancel.check()?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut request = self
            .post(p)
            .query(&[("default_format", FORMAT), ("query_id", id.as_str())]);
        if mode == Request::Start {
            self.session = Some(uuid::Uuid::new_v4().to_string());
        }
        if let Some(session) = &self.session {
            request = request.query(&[
                ("session_id", session.as_str()),
                ("session_timeout", "3600"),
            ]);
            if mode != Request::Start {
                // Refuse to silently recreate a session after a server restart
                // or an idle timeout. In particular, never replay a write.
                request = request.query(&[("session_check", "1")]);
            }
        }
        if self.session.is_none() {
            request = request.query(&[("database", &p.options.database)]);
        }
        if mode == Request::Browse {
            request = request.query(&[("readonly", "1")]);
        }
        let query = request.body(sql.to_owned());
        let (result, stop) = self.rt.block_on(async {
            let timeout = async {
                if let Some(limit) = p.options.statement_time() {
                    tokio::time::sleep(limit).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => (Err(anyhow::anyhow!(tr::query_cancelled())), true),
                _ = timeout => (Err(anyhow::anyhow!(tr::query_timeout())), true),
                result = receive(query, cancel, sink) => (result, cancel.requested()),
            }
        });
        if stop {
            let stop = self
                .post(p)
                .timeout(Duration::from_secs(3))
                .body(format!("KILL QUERY WHERE query_id = '{id}' SYNC"));
            // Some roles can run queries but cannot read system.processes.
            // Cancellation still releases the local reader in that case.
            let _ = self.rt.block_on(async { stop.send().await?.bytes().await });
        }
        if let Err(e) = &result
            && self.session.is_some()
        {
            self.closed = e.to_string().contains("SESSION_NOT_FOUND")
                || e.to_string().contains("Session not found");
        }
        cancel.check()?;
        result
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    Start,
    User,
    Metadata,
    Browse,
}

async fn receive(request: RequestBuilder, cancel: &Cancel, sink: &mut dyn RowSink) -> Result<()> {
    let mut response = request.send().await.map_err(reqwest::Error::without_url)?;
    if !response.status().is_success()
        || response
            .headers()
            .contains_key("X-ClickHouse-Exception-Code")
    {
        return server_error(response).await;
    }
    let raw = response
        .headers()
        .get("X-ClickHouse-Format")
        .and_then(|h| h.to_str().ok())
        .filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case(FORMAT));
    let mut rows = if let Some(format) = raw {
        sink.columns(vec![format.to_owned()])?;
        Rows::Raw
    } else {
        Rows::Names
    };
    let mut pending = Vec::new();
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        for fragment in bytes.split_inclusive(|&byte| byte == b'\n') {
            cancel.check()?;
            if let Some(line) = fragment.strip_suffix(b"\n") {
                if pending.is_empty() {
                    rows.line(line, sink)?;
                } else {
                    pending.extend_from_slice(line);
                    rows.line(&pending, sink)?;
                    pending.clear();
                }
            } else {
                pending.extend_from_slice(fragment);
            }
        }
    }
    if !pending.is_empty() {
        rows.line(&pending, sink)?;
    }
    ensure!(
        !matches!(rows, Rows::Types(_)),
        tr::clickhouse_invalid_response()
    );
    Ok(())
}

async fn server_error(mut response: Response) -> Result<()> {
    let status = response.status();
    let mut message = Vec::new();
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        let take = bytes.len().min(ERROR_LIMIT - message.len());
        message.extend_from_slice(&bytes[..take]);
        if message.len() == ERROR_LIMIT {
            break;
        }
    }
    bail!(
        "ClickHouse HTTP {status} · {}",
        String::from_utf8_lossy(&message).trim()
    )
}

enum Rows {
    Names,
    Types(usize),
    Data(Vec<FieldType>),
    Raw,
}

impl Rows {
    fn line(&mut self, line: &[u8], sink: &mut dyn RowSink) -> Result<()> {
        // Errors may arrive after an HTTP 200 and some complete result rows.
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.starts_with(b"Code: ") || line.starts_with(b"__exception__") {
            bail!(
                "{}",
                String::from_utf8_lossy(&line[..line.len().min(ERROR_LIMIT)])
            )
        }
        if matches!(self, Self::Raw) {
            return sink.row(vec![Cell::new(String::from_utf8_lossy(line), Kind::Text)]);
        }
        if line.is_empty() {
            return Ok(());
        }
        match self {
            Self::Names => {
                let names: Vec<String> =
                    serde_json::from_slice(line).context(tr::clickhouse_invalid_response())?;
                *self = Self::Types(names.len());
                sink.columns(names)?;
            }
            Self::Types(count) => {
                let types: Vec<String> =
                    serde_json::from_slice(line).context(tr::clickhouse_invalid_response())?;
                ensure!(types.len() == *count, tr::clickhouse_invalid_response());
                let fields = types
                    .iter()
                    .map(|t| FieldType::parse(t))
                    .collect::<Vec<_>>();
                sink.temporal_columns(fields.iter().map(|f| f.temporal).collect());
                *self = Self::Data(fields);
            }
            Self::Data(fields) => {
                let values: Vec<Value> =
                    serde_json::from_slice(line).context(tr::clickhouse_invalid_response())?;
                ensure!(
                    values.len() == fields.len(),
                    tr::clickhouse_invalid_response()
                );
                sink.row(
                    fields
                        .iter()
                        .zip(values)
                        .map(|(field, value)| field.cell(value))
                        .collect(),
                )?;
            }
            Self::Raw => unreachable!(),
        }
        Ok(())
    }
}

struct FieldType {
    temporal: Option<Temporal>,
    numeric: bool,
    boolean: bool,
}
impl FieldType {
    fn parse(mut ty: &str) -> Self {
        while let Some(inner) = ty
            .strip_prefix("Nullable(")
            .or_else(|| ty.strip_prefix("LowCardinality("))
            .and_then(|v| v.strip_suffix(')'))
        {
            ty = inner;
        }
        let temporal = if matches!(ty, "Date" | "Date32") {
            Some(Temporal::Date)
        } else if ty.starts_with("DateTime") {
            Some(Temporal::Timestamp)
        } else {
            None
        };
        Self {
            temporal,
            numeric: ["Int", "UInt", "Decimal", "Float"]
                .iter()
                .any(|prefix| ty.starts_with(prefix)),
            boolean: ty == "Bool",
        }
    }

    fn cell(&self, value: Value) -> Cell {
        match value {
            Value::Null => Cell::null(),
            Value::Bool(v) => Cell::new(v.to_string(), Kind::Bool),
            Value::Number(v) if self.boolean => {
                Cell::new((v.as_u64() == Some(1)).to_string(), Kind::Bool)
            }
            Value::Number(v) => Cell::new(v.to_string(), Kind::Number),
            // UInt64, UInt128 and Decimal can arrive quoted. Never route them through f64.
            Value::String(v) if self.numeric && v.parse::<serde_json::Number>().is_ok() => {
                Cell::new(v, Kind::Number)
            }
            Value::String(v) => Cell::new(v, Kind::Text),
            v => Cell::new(v.to_string(), Kind::Text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_rows_preserve_exact_numbers_nested_values_and_nulls() -> Result<()> {
        let mut state = Rows::Names;
        let mut grid = Grid::default();
        for line in [
            r#"["id","text","time","nullable","data","flag","cost"]"#,
            r#"["UInt64","LowCardinality(String)","DateTime64(6)","Nullable(String)","Array(String)","Bool","Decimal(24, 6)"]"#,
            r#"["18446744073709551615","0012","2025-01-02 03:04:05.001002",null,["one","two"],true,123456789012345678.123456]"#,
        ] {
            state.line(line.as_bytes(), &mut grid)?;
        }
        let row = &grid.rows[0];
        assert_eq!(row[0], Cell::new("18446744073709551615", Kind::Number));
        assert_eq!(row[1], Cell::new("0012", Kind::Text));
        assert_eq!(grid.temporal(2), Some(Temporal::Timestamp));
        assert_eq!(row[3], Cell::null());
        assert_eq!(row[4], r#"["one","two"]"#);
        assert_eq!(row[5].kind, Kind::Bool);
        assert_eq!(row[6], "123456789012345678.123456");
        assert!(state.line(b"[1, 2]", &mut grid).is_err());
        let err = state
            .line(b"Code: 241. DB::Exception: Memory limit", &mut grid)
            .unwrap_err();
        assert!(err.to_string().contains("Memory limit"));
        Ok(())
    }
}
