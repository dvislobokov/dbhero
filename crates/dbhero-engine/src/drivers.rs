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
use dbhero_core::Dialect;
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

#[cfg(feature = "cassandra")]
pub(super) mod cassandra;
#[cfg(feature = "clickhouse")]
mod clickhouse;
#[cfg(feature = "mongo")]
pub(super) mod mongo;
#[cfg(feature = "redis")]
mod redisdb;

// Keep driver I/O alive between UI actions. Background metadata requests
// share pools. Each console still creates a separate logical session.
#[cfg_attr(
    not(any(
        feature = "mongo",
        feature = "redis",
        feature = "cassandra",
        feature = "clickhouse"
    )),
    allow(dead_code)
)]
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

/// Everything the UI and profile code need to know about a network driver.
/// Adding a driver means adding its module and one entry to `DRIVERS`.
pub struct DriverInfo {
    pub engine: Engine,
    /// Stable profile and form id; matches the icon index.
    pub id: usize,
    pub name: &'static str,
    pub dialect: Dialect,
    pub default_port: fn(tls: bool) -> u16,
    pub default_database: &'static str,
    pub default_user: &'static str,
    pub database_label: fn() -> &'static str,
    pub has_auth_source: bool,
    pub hint: fn() -> &'static str,
    /// Position among network drivers in the new connection list.
    pub order: usize,
    connect: fn(&Arc<Profile>) -> Result<Box<dyn Connection>>,
}

pub const DRIVERS: &[DriverInfo] = &[
    #[cfg(feature = "clickhouse")]
    DriverInfo {
        engine: Engine::ClickHouse,
        id: 8,
        name: "ClickHouse",
        dialect: Dialect::ClickHouse,
        default_port: |tls| if tls { 8443 } else { 8123 },
        default_database: "default",
        default_user: "default",
        database_label: tr::database,
        has_auth_source: false,
        hint: tr::clickhouse_connection,
        order: 0,
        connect: |p| Ok(Box::new(clickhouse::Client::new(p.clone())?)),
    },
    #[cfg(feature = "cassandra")]
    DriverInfo {
        engine: Engine::Cassandra,
        id: 9,
        name: "Cassandra",
        dialect: Dialect::Cassandra,
        default_port: |_| 9042,
        default_database: "system",
        default_user: "",
        database_label: tr::cql_keyspace,
        has_auth_source: false,
        hint: tr::cassandra_connection,
        order: 1,
        connect: |p| Ok(Box::new(cassandra::Client::new(p.clone()))),
    },
    #[cfg(feature = "mongo")]
    DriverInfo {
        engine: Engine::Mongo,
        id: 5,
        name: "MongoDB",
        dialect: Dialect::Mongo,
        default_port: |_| 27017,
        default_database: "test",
        default_user: "",
        database_label: tr::database,
        has_auth_source: true,
        hint: tr::mongo_connection,
        order: 2,
        connect: |p| Ok(Box::new(mongo::Client::new(p.clone()))),
    },
    #[cfg(feature = "redis")]
    DriverInfo {
        engine: Engine::Redis,
        id: 7,
        name: "Redis",
        dialect: Dialect::Redis,
        default_port: |_| 6379,
        default_database: "0",
        default_user: "",
        database_label: tr::redis_database_index,
        has_auth_source: false,
        hint: tr::redis_connection,
        order: 3,
        connect: |p| Ok(Box::new(redisdb::Client::new(p.clone()))),
    },
];

/// Network drivers in the order they appear in the new connection list.
pub fn ordered() -> impl Iterator<Item = &'static DriverInfo> {
    let mut drivers: Vec<_> = DRIVERS.iter().collect();
    drivers.sort_by_key(|d| d.order);
    drivers.into_iter()
}

/// Wire-compatible databases served by an existing driver with their own defaults.
pub struct Preset {
    /// Stable key stored in `Profile::preset`.
    pub slug: &'static str,
    pub name: &'static str,
    /// Base driver id: 2 PostgreSQL, 3 MySQL, 5 MongoDB, 9 Cassandra.
    pub driver: usize,
    pub port: u16,
    pub database: &'static str,
    pub user: &'static str,
    pub hint: fn() -> &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        slug: "cockroachdb",
        name: "CockroachDB",
        driver: 2,
        port: 26257,
        database: "defaultdb",
        user: "root",
        hint: tr::cockroach_hint,
    },
    Preset {
        slug: "redshift",
        name: "Redshift",
        driver: 2,
        port: 5439,
        database: "dev",
        user: "",
        hint: tr::redshift_hint,
    },
    Preset {
        slug: "greenplum",
        name: "Greenplum",
        driver: 2,
        port: 5432,
        database: "postgres",
        user: "gpadmin",
        hint: tr::greenplum_hint,
    },
    Preset {
        slug: "tidb",
        name: "TiDB",
        driver: 3,
        port: 4000,
        database: "test",
        user: "root",
        hint: tr::tidb_hint,
    },
    #[cfg(feature = "cassandra")]
    Preset {
        slug: "scylladb",
        name: "ScyllaDB",
        driver: 9,
        port: 9042,
        database: "system",
        user: "",
        hint: tr::scylla_hint,
    },
    Preset {
        slug: "aurora-mysql",
        name: "Aurora MySQL",
        driver: 3,
        port: 3306,
        database: "mysql",
        user: "admin",
        hint: tr::aurora_hint,
    },
    #[cfg(feature = "mongo")]
    Preset {
        slug: "documentdb",
        name: "Amazon DocumentDB",
        driver: 5,
        port: 27017,
        database: "admin",
        user: "",
        hint: tr::documentdb_hint,
    },
    Preset {
        slug: "singlestore",
        name: "SingleStore",
        driver: 3,
        port: 3306,
        database: "memsql",
        user: "root",
        hint: tr::singlestore_hint,
    },
    Preset {
        slug: "yugabytedb",
        name: "YugabyteDB",
        driver: 2,
        port: 5433,
        database: "yugabyte",
        user: "yugabyte",
        hint: tr::yugabytedb_hint,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    #[cfg(feature = "clickhouse")]
    ClickHouse,
    #[cfg(feature = "cassandra")]
    Cassandra,
    #[cfg(feature = "mongo")]
    Mongo,
    #[cfg(feature = "redis")]
    Redis,
}
impl Engine {
    pub fn info(self) -> &'static DriverInfo {
        DRIVERS
            .iter()
            .find(|d| d.engine == self)
            .expect("every engine has a registry entry")
    }
    pub fn from_id(id: usize) -> Option<Self> {
        DRIVERS.iter().find(|d| d.id == id).map(|d| d.engine)
    }
    pub fn id(self) -> usize {
        self.info().id
    }
    pub fn dialect(self) -> Dialect {
        self.info().dialect
    }
    pub fn port(self, tls: bool) -> u16 {
        (self.info().default_port)(tls)
    }
    pub fn database(self) -> &'static str {
        self.info().default_database
    }
    pub fn default_user(self) -> &'static str {
        self.info().default_user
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
        #[cfg(feature = "mongo")]
        {
            if self == Self::Mongo {
                ensure!(
                    !auth_source.contains('\0') && (!user.is_empty() || password.is_empty()),
                    tr::mongo_credentials()
                );
            }
        }
        #[cfg(feature = "cassandra")]
        {
            if self == Self::Cassandra {
                ensure!(
                    !user.is_empty() || password.is_empty(),
                    tr::cql_invalid_credentials()
                );
            }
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
        #[cfg(feature = "redis")]
        {
            if self == Self::Redis {
                options.database = redisdb::database(&options.database)?.to_string();
            }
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
            state: Default::default(),
            auth_source: auth_source.into(),
            options,
            user: Zeroizing::new(user.into()),
            password: Zeroizing::new(password.into()),
        })))
    }
}

pub struct Profile {
    pub engine: Engine,
    /// Pools and caches owned by a driver, keyed by their type, so `Profile`
    /// does not need a new field for every driver.
    state: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
    pub auth_source: String,
    pub options: Options,
    user: Zeroizing<String>,
    password: Zeroizing<String>,
}
impl Profile {
    #[cfg_attr(not(feature = "redis"), allow(dead_code))]
    pub(super) fn state<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut states = self.state.lock().unwrap_or_else(|e| e.into_inner());
        states
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()))
            .clone()
            .downcast::<T>()
            .unwrap_or_else(|_| unreachable!("driver state is keyed by its type"))
    }
    pub fn visible_keys(&self, database: Option<&str>) -> Vec<String> {
        // SELECT changes only the console. The browser still scans the profile's database.
        if database.is_some_and(|db| db != self.options.database) {
            return Vec::new();
        }
        #[cfg(feature = "redis")]
        {
            self.state::<redisdb::Cache>().loaded()
        }
        #[cfg(not(feature = "redis"))]
        {
            Vec::new()
        }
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
        #[cfg(feature = "mongo")]
        {
            if self.engine == Engine::Mongo {
                hash.update((self.auth_source.len() as u64).to_le_bytes());
                hash.update(&self.auth_source);
            }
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
        (self.engine.info().connect)(self)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_registry_is_consistent() {
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut orders = std::collections::HashSet::new();
        for d in DRIVERS {
            assert!(ids.insert(d.id), "duplicate driver id {}", d.id);
            assert!(names.insert(d.name), "duplicate driver name {}", d.name);
            assert!(orders.insert(d.order), "duplicate order for {}", d.name);
            assert!(!d.name.is_empty());
            assert!(d.id > 0 && d.id < 10);
            assert!(
                !matches!(d.id, 1 | 2 | 3 | 4 | 6),
                "built-in driver id {}",
                d.id
            );
            assert!((d.default_port)(false) > 0 && (d.default_port)(true) > 0);
            assert_eq!(Engine::from_id(d.id), Some(d.engine));
            assert_eq!(d.engine.id(), d.id);
            assert_eq!(d.engine.dialect(), d.dialect);
            assert_eq!(d.engine.port(false), (d.default_port)(false));
            assert_eq!(d.engine.port(true), (d.default_port)(true));
            assert_eq!(d.engine.database(), d.default_database);
            assert_eq!(d.engine.default_user(), d.default_user);
            assert_eq!(d.engine.info().name, d.name);
        }
        let ids: Vec<_> = DRIVERS.iter().map(|d| d.id).collect();
        #[allow(unused_mut)]
        let mut expected = Vec::new();
        #[cfg(feature = "clickhouse")]
        expected.push(8);
        #[cfg(feature = "cassandra")]
        expected.push(9);
        #[cfg(feature = "mongo")]
        expected.push(5);
        #[cfg(feature = "redis")]
        expected.push(7);
        for &id in &expected {
            assert!(
                ids.contains(&id),
                "driver id {id} is stored in saved profiles"
            );
        }
        let ordered: Vec<_> = ordered().map(|d| d.id).collect();
        assert_eq!(ordered, expected);
        assert_eq!(ordered.len(), DRIVERS.len());
    }

    #[cfg(all(feature = "cassandra", feature = "mongo"))]
    #[test]
    fn preset_registry_is_consistent() {
        let mut slugs = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for p in PRESETS {
            assert!(
                !p.slug.is_empty() && slugs.insert(p.slug),
                "slug {}",
                p.slug
            );
            assert!(
                !p.name.is_empty() && names.insert(p.name),
                "name {}",
                p.name
            );
            assert!(!(p.hint)().is_empty());
            assert!(p.driver == 2 || p.driver == 3 || Engine::from_id(p.driver).is_some());
            assert!(p.port > 0);
            assert!(!p.database.is_empty());
        }
        let slugs: Vec<_> = PRESETS.iter().map(|p| p.slug).collect();
        assert_eq!(
            slugs,
            [
                "cockroachdb",
                "redshift",
                "greenplum",
                "tidb",
                "scylladb",
                "aurora-mysql",
                "documentdb",
                "singlestore",
                "yugabytedb"
            ]
        );
        let names: Vec<_> = PRESETS.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "CockroachDB",
                "Redshift",
                "Greenplum",
                "TiDB",
                "ScyllaDB",
                "Aurora MySQL",
                "Amazon DocumentDB",
                "SingleStore",
                "YugabyteDB"
            ]
        );
        assert_eq!(PRESETS[2].driver, 2);
        assert_eq!(PRESETS[4].driver, Engine::Cassandra.id());
        assert_eq!(PRESETS[5].driver, 3);
        assert_eq!(PRESETS[6].driver, Engine::Mongo.id());
        assert_eq!(PRESETS[7].driver, 3);
        assert_eq!(PRESETS[8].driver, 2);
    }
}
