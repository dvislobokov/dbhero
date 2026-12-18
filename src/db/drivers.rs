//! Network drivers with their own query protocol. Interactive requests own a
//! long-lived connection. Background reads never inherit its session state.
use super::{
    catalog::Category,
    console::{Results, Status},
    diagram::{Metadata, TableId},
    server::{Options, Tls},
    symbols::{Columns, Relation, Symbols},
    *,
};
use crate::editor::Dialect;
use std::sync::Arc;
use zeroize::Zeroizing;

pub(super) mod cassandra;
mod clickhouse;
pub(super) mod mongo;
mod redisdb;

// Keep driver I/O alive between UI actions. Background metadata requests
// share pools. Each console still creates a separate logical session.
fn runtime() -> Result<&'static tokio::runtime::Runtime> {
    static RT: std::sync::OnceLock<std::io::Result<tokio::runtime::Runtime>> =
        std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("dbhero-network")
            .enable_all()
            .build()
    })
    .as_ref()
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    ClickHouse,
    Cassandra,
    Mongo,
    Redis,
}
impl Engine {
    pub fn from_id(id: usize) -> Option<Self> {
        match id {
            8 => Some(Self::ClickHouse),
            9 => Some(Self::Cassandra),
            5 => Some(Self::Mongo),
            7 => Some(Self::Redis),
            _ => None,
        }
    }
    pub fn id(self) -> usize {
        match self {
            Self::ClickHouse => 8,
            Self::Cassandra => 9,
            Self::Mongo => 5,
            Self::Redis => 7,
        }
    }
    pub fn dialect(self) -> Dialect {
        match self {
            Self::ClickHouse => Dialect::ClickHouse,
            Self::Cassandra => Dialect::Cassandra,
            Self::Mongo => Dialect::Mongo,
            Self::Redis => Dialect::Redis,
        }
    }
    pub fn port(self, tls: bool) -> u16 {
        match self {
            Self::ClickHouse if tls => 8443,
            Self::ClickHouse => 8123,
            Self::Cassandra => 9042,
            Self::Mongo => 27017,
            Self::Redis => 6379,
        }
    }
    pub fn database(self) -> &'static str {
        match self {
            Self::ClickHouse => "default",
            Self::Cassandra => "system",
            Self::Mongo => "test",
            Self::Redis => "0",
        }
    }
    pub fn default_user(self) -> &'static str {
        match self {
            Self::ClickHouse => "default",
            Self::Cassandra | Self::Mongo | Self::Redis => "",
        }
    }
    pub fn prepare(self, options: &Options, user: &str, password: &str) -> Result<Source> {
        self.prepare_with_auth(options, user, password, "admin")
    }
    pub fn prepare_with_auth(
        self,
        options: &Options,
        user: &str,
        password: &str,
        auth_source: &str,
    ) -> Result<Source> {
        tls::init();
        let auth_source = if auth_source.is_empty() {
            "admin"
        } else {
            auth_source
        };
        if self == Self::Mongo {
            ensure!(
                !auth_source.contains('\0') && (!user.is_empty() || password.is_empty()),
                tr::mongo_credentials()
            );
        }
        if self == Self::Cassandra {
            ensure!(
                !user.is_empty() || password.is_empty(),
                tr::cql_invalid_credentials()
            );
        }
        ensure!(
            !options.shared_memory && !options.windows_auth,
            tr::ms_windows_only()
        );
        ensure!(options.port > 0, tr::port_range());
        ensure!(options.connect_timeout > 0, tr::timeout_positive());
        ensure!(
            options.tls == Tls::VerifyFull || options.ca.is_none(),
            tr::invalid_server_tls()
        );
        let mut options = options.clone();
        if options.database.is_empty() {
            options.database = self.database().into();
        }
        if self == Self::Redis {
            options.database = redisdb::database(&options.database)?.to_string();
        }
        let user = if user.is_empty() {
            self.default_user()
        } else {
            user
        };
        let host = options.host.as_str();
        ensure!(
            !host.is_empty()
                && !host.contains(['/', '\\', '?', '#', '@', '%'])
                && !host.chars().any(|c| c.is_whitespace() || c.is_control())
                && !options.database.contains('\0'),
            tr::required_fields()
        );
        if host.contains([':', '[', ']']) {
            let addr = host
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(host);
            options.host = addr
                .parse::<std::net::Ipv6Addr>()
                .context(tr::required_fields())?
                .to_string();
        }
        Ok(Source::Driver(Arc::new(Profile {
            engine: self,
            cql: Default::default(),
            mongo: Default::default(),
            redis: Default::default(),
            auth_source: auth_source.into(),
            options,
            user: Zeroizing::new(user.into()),
            password: Zeroizing::new(password.into()),
        })))
    }
}

pub struct Profile {
    pub engine: Engine,
    cql: cassandra::Pool,
    mongo: mongo::Pool,
    redis: redisdb::Cache,
    pub auth_source: String,
    pub options: Options,
    user: Zeroizing<String>,
    password: Zeroizing<String>,
}
impl Profile {
    pub(crate) fn visible_keys(&self, database: Option<&str>) -> Vec<String> {
        // SELECT changes only the console. The browser still scans the profile's database.
        if database.is_some_and(|db| db != self.options.database) {
            return Vec::new();
        }
        self.redis.loaded()
    }
    pub(super) fn in_database(&self, database: &str) -> Result<Source> {
        let mut options = self.options.clone();
        options.database = database.into();
        self.engine
            .prepare_with_auth(&options, &self.user, &self.password, &self.auth_source)
    }
    pub fn endpoint(&self) -> String {
        let Options { host, port, .. } = &self.options;
        if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        }
    }
    pub fn hash_source(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        if self.engine == Engine::Mongo {
            hash.update((self.auth_source.len() as u64).to_le_bytes());
            hash.update(&self.auth_source);
        }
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
    pub fn check(self: &Arc<Self>) -> Result<String> {
        self.connect()?.check()
    }
    pub(super) fn connect(self: &Arc<Self>) -> Result<Box<dyn Connection>> {
        match self.engine {
            Engine::ClickHouse => Ok(Box::new(clickhouse::Client::new(self.clone())?)),
            Engine::Cassandra => Ok(Box::new(cassandra::Client::new(self.clone()))),
            Engine::Mongo => Ok(Box::new(mongo::Client::new(self.clone()))),
            Engine::Redis => Ok(Box::new(redisdb::Client::new(self.clone()))),
        }
    }
}

pub(super) trait Connection {
    fn check(&mut self) -> Result<String>;
    fn catalog(&mut self, cancel: &Cancel) -> Result<Catalog>;
    fn describe(&mut self, schema: &str, name: &str, cancel: &Cancel) -> Result<Table>;
    fn objects(
        &mut self,
        schema: &str,
        kind: Category,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>>;
    fn search(&mut self, prefix: &str, offset: i64, cancel: &Cancel) -> Result<Vec<search::Hit>>;
    fn symbols(&mut self) -> Result<Symbols>;
    fn routine_definition(&mut self, _schema: &str, _name: &str) -> Result<String> {
        Ok(String::new())
    }
    fn object_definition(&mut self, object: &catalog::Object) -> Result<String> {
        match object.kind {
            Category::Functions | Category::Aggregates => {
                self.routine_definition(&object.schema, &object.name)
            }
            _ => Ok(String::new()),
        }
    }
    fn columns(&mut self, tables: &[Relation]) -> Result<Vec<Columns>>;
    fn diagram(&mut self, ids: &[TableId]) -> Result<Metadata>;
    fn scan(
        &mut self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace>;
    fn start_session(&mut self) -> Result<Namespace>;
    fn closed(&self) -> bool;
    fn run(
        &mut self,
        read: &Read,
        cancel: &Cancel,
        out: &mut Results,
        status: &mut Status,
    ) -> Result<()>;
}
