//! Redis commands are sent as RESP arguments. No shell is invoked.
//! Each console owns its connection, including WATCH, MULTI and SELECT.
//! Discovery uses independent connections and never issues KEYS.
use super::*;
use crate::editor::{context, redis as syntax};
use redis::{
    AsyncConnectionConfig, Client as RedisClient, Cmd, ConnectionAddr, IntoConnectionInfo,
    RedisConnectionInfo, TlsCertificates, Value, aio::MultiplexedConnection as Socket,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod keys;
pub(super) use keys::Cache;
mod reply;
#[cfg(test)]
mod tests;

pub(super) struct Client {
    profile: Arc<Profile>,
    socket: Option<Socket>,
    // SELECT inside MULTI takes effect only at a successful EXEC slot.
    queued: Vec<Option<u32>>,
}

pub(super) fn database(value: &str) -> Result<u32> {
    ensure!(
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
        tr::redis_database()
    );
    let index = value.parse::<u32>().context(tr::redis_database())?;
    ensure!(index <= i32::MAX as u32, tr::redis_database());
    Ok(index)
}

fn namespace(index: u32) -> Namespace {
    Namespace::fixed(index.to_string(), index.to_string())
}

fn selected(args: &[Vec<u8>]) -> Option<u32> {
    let [cmd, id] = args else { return None };
    if !cmd.eq_ignore_ascii_case(b"SELECT") {
        return None;
    }
    std::str::from_utf8(id).ok()?.parse().ok()
}

// The driver's Display implementation prints Rust variant names (e.g. ExecAbort).
// Preserve the server's RESP error code in the console and inside EXEC replies.
fn server_message(error: &redis::ServerError) -> String {
    let code = error.code();
    match error.details() {
        Some(text) if !text.is_empty() => format!("{code} {text}"),
        _ => code.to_owned(),
    }
}

fn checked(reply: Value) -> Result<Value> {
    match reply {
        Value::ServerError(error) => bail!(server_message(&error)),
        value => Ok(value),
    }
}

fn command(args: &[Vec<u8>]) -> Result<(String, Cmd)> {
    let name = std::str::from_utf8(&args[0])?.to_ascii_uppercase();
    let mut cmd = redis::cmd(&name);
    for arg in &args[1..] {
        cmd.arg(arg.as_slice());
    }
    Ok((name, cmd))
}

impl Client {
    pub fn new(profile: Arc<Profile>) -> Self {
        Self {
            profile,
            socket: None,
            queued: Vec::new(),
        }
    }
    fn client(&self) -> Result<RedisClient> {
        let p = &self.profile;
        let o = &p.options;
        let mut settings = RedisConnectionInfo::default()
            .set_db(i64::from(database(&o.database)?))
            .set_skip_set_lib_name();
        if !p.user.is_empty() {
            settings = settings.set_username(p.user.as_str());
        }
        if !p.user.is_empty() || !p.password.is_empty() {
            settings = settings.set_password(p.password.as_str());
        }
        let mut info = (o.host.clone(), o.port)
            .into_connection_info()?
            .set_redis_settings(settings);
        if o.tls != Tls::Disable {
            info = info.set_addr(ConnectionAddr::TcpTls {
                host: o.host.clone(),
                port: o.port,
                insecure: o.tls == Tls::Require,
                tls_params: None,
            });
            if let Some(path) = &o.ca {
                return Ok(RedisClient::build_with_tls(
                    info,
                    TlsCertificates {
                        client_tls: None,
                        root_cert: Some(std::fs::read(path)?),
                    },
                )?);
            }
        }
        Ok(RedisClient::open(info)?)
    }

    fn open(&self, cancel: &Cancel) -> Result<Socket> {
        cancel.check()?;
        let o = &self.profile.options;
        let client = self.client()?;
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(o.connect_time()))
            .set_response_timeout(o.statement_time());
        runtime()?.block_on(async {
            tokio::select! {
                biased;
                _=cancel.cancelled()=>bail!(tr::query_cancelled()),
                result=client.get_multiplexed_async_connection_with_config(&config)=>Ok(result?),
            }
        })
    }

    fn send(&mut self, cmd: &Cmd, cancel: &Cancel) -> Result<Value> {
        cancel.check()?;
        let sock = self.socket.as_mut().context(tr::console_disconnected())?;
        let result = runtime()?.block_on(async {
            tokio::select! {
                biased;
                _=cancel.cancelled()=>bail!(tr::query_cancelled()),
                reply=sock.send_packed_command(cmd)=>Ok::<_,anyhow::Error>(reply),
            }
        });
        match result {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(err)) => {
                if err.is_timeout() || err.is_io_error() || err.is_connection_dropped() {
                    self.socket = None;
                }
                Err(err.into())
            }
            Err(err) => {
                // Never reuse a connection with an outstanding blocking command.
                self.socket = None;
                Err(err)
            }
        }
    }

    fn observe(&mut self, name: &str, args: &[Vec<u8>], reply: &Value, status: &mut Status) {
        if matches!(reply,Value::SimpleString(s) if s=="QUEUED") {
            self.queued.push(selected(args));
            return;
        }
        if name == "EXEC" {
            if let Value::Array(values) = reply {
                for (id, value) in self.queued.iter().zip(values) {
                    if let Some(id) = id
                        && matches!(value, Value::Okay)
                    {
                        status.namespace = namespace(*id);
                    }
                }
            }
            self.queued.clear();
            status.transaction = false;
        } else if !matches!(reply, Value::ServerError(_)) {
            match name {
                "SELECT" => {
                    if let Some(id) = selected(args) {
                        status.namespace = namespace(id);
                    }
                }
                "MULTI" => {
                    self.queued.clear();
                    status.transaction = true;
                }
                "DISCARD" | "RESET" => {
                    self.queued.clear();
                    status.transaction = false;
                    if name == "RESET" {
                        status.namespace = namespace(0);
                    }
                }
                _ => {}
            }
        }
    }
}

impl super::Connection for Client {
    fn check(&mut self) -> Result<String> {
        self.socket = Some(self.open(&Cancel::default())?);
        checked(self.send(&redis::cmd("PING"), &Cancel::default())?)?;
        Ok(format!("Redis · {}", self.profile.endpoint()))
    }
    fn catalog(&mut self, cancel: &Cancel) -> Result<Catalog> {
        self.socket = Some(self.open(cancel)?);
        if let Value::ServerError(e) = self.send(&redis::cmd("PING"), cancel)?
            && e.code() != "NOPERM"
        {
            bail!(server_message(&e));
        }
        let id = database(&self.profile.options.database)?;
        let siblings = self.databases(id, cancel)?;
        Ok(Catalog {
            namespace: namespace(id),
            schemas: vec![id.to_string()],
            siblings,
            ..Default::default()
        })
    }
    fn describe(&mut self, _: &str, _: &str, _: &Cancel) -> Result<Table> {
        bail!(tr::redis_keys_hint())
    }
    fn objects(
        &mut self,
        schema: &str,
        kind: Category,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>> {
        ensure!(
            schema == self.profile.options.database && kind == Category::RedisKeys,
            tr::context_changed()
        );
        self.keys("", offset, cancel)
    }
    fn search(&mut self, prefix: &str, offset: i64, cancel: &Cancel) -> Result<Vec<search::Hit>> {
        self.keys(prefix, offset, cancel)?
            .into_iter()
            .map(|(key, description)| {
                search::Hit::from_row([
                    self.profile.options.database.clone(),
                    key,
                    "r".into(),
                    String::new(),
                    description,
                    String::new(),
                ])
            })
            .collect()
    }
    fn symbols(&mut self) -> Result<Symbols> {
        Ok(Symbols::default())
    }
    fn columns(&mut self, tables: &[Relation]) -> Result<Vec<Columns>> {
        Ok(vec![Vec::new(); tables.len()])
    }
    fn diagram(&mut self, _: &[TableId]) -> Result<Metadata> {
        bail!(tr::redis_keys_hint())
    }
    fn scan(&mut self, _: &Read, _: bool, _: &Cancel, _: &mut dyn RowSink) -> Result<Namespace> {
        bail!(tr::redis_keys_hint())
    }
    fn start_session(&mut self) -> Result<Namespace> {
        self.socket = Some(self.open(&Cancel::default())?);
        Ok(namespace(database(&self.profile.options.database)?))
    }
    fn closed(&self) -> bool {
        self.socket.is_none()
    }
    fn run(
        &mut self,
        read: &Read,
        cancel: &Cancel,
        out: &mut Results,
        status: &mut Status,
    ) -> Result<()> {
        for span in context::segments(&read.sql, Dialect::Redis) {
            let args = syntax::args(&read.sql[span])?;
            let (name, cmd) = command(&args)?;
            let response = self.send(&cmd, cancel)?;
            self.observe(&name, &args, &response, status);
            out.namespace = status.namespace.clone();
            let response = checked(response)?;
            reply::write(&name, &args, response, cancel, out)?;
        }
        Ok(())
    }
}
