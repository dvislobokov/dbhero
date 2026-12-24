use anyhow::{Context, Result, ensure};
use dbhero_core::i18n as tr;
use dbhero_engine::{
    pg::Mode,
    server::{Engine, Options as ServerOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "driver", rename_all = "lowercase", deny_unknown_fields)]
pub enum Settings {
    Clickhouse(ServerOptions),
    Cassandra(ServerOptions),
    Redis(ServerOptions),
    Mongodb {
        options: ServerOptions,
        auth_source: String,
    },
    Mysql(ServerOptions),
    Mariadb(ServerOptions),
    Mssql(ServerOptions),
    Sqlite {
        file: PathBuf,
    },
    Duckdb {
        file: PathBuf,
    },
    Postgres {
        host: String,
        port: u16,
        database: String,
        ssl_mode: Mode,
        ca: Option<PathBuf>,
        client: Client,
        sni: bool,
        hostaddr: Option<std::net::IpAddr>,
        application: String,
        connect_timeout: u32,
        statement_timeout: u32,
        keepalive: u32,
        channel_binding: Binding,
    },
}
impl Settings {
    pub fn driver_id(&self) -> usize {
        use dbhero_engine::drivers::Engine as Net;
        match self {
            Settings::Sqlite { .. } => 1,
            Settings::Duckdb { .. } => 10,
            Settings::Postgres { .. } => 2,
            Settings::Mysql(_) => 3,
            Settings::Mssql(_) => 4,
            Settings::Mariadb(_) => 6,
            Settings::Clickhouse(_) => Net::ClickHouse.id(),
            Settings::Cassandra(_) => Net::Cassandra.id(),
            Settings::Redis(_) => Net::Redis.id(),
            Settings::Mongodb { .. } => Net::Mongo.id(),
        }
    }
    pub fn network(&self) -> Option<(&ServerOptions, Option<&str>)> {
        match self {
            Settings::Mysql(o)
            | Settings::Mssql(o)
            | Settings::Mariadb(o)
            | Settings::Clickhouse(o)
            | Settings::Cassandra(o)
            | Settings::Redis(o) => Some((o, None)),
            Settings::Mongodb {
                options,
                auth_source,
            } => Some((options, Some(auth_source.as_str()))),
            Settings::Sqlite { .. } | Settings::Duckdb { .. } | Settings::Postgres { .. } => None,
        }
    }
    pub fn from_network(driver: usize, options: ServerOptions, auth_source: &str) -> Result<Self> {
        use dbhero_engine::drivers::Engine as Net;
        match Engine::from_id(driver) {
            Some(Engine::Mysql) => return Ok(Settings::Mysql(options)),
            Some(Engine::Maria) => return Ok(Settings::Mariadb(options)),
            Some(Engine::Ms) => return Ok(Settings::Mssql(options)),
            None => {}
        }
        let engine = Net::from_id(driver).context(tr::driver_unavailable())?;
        Ok(match engine {
            Net::ClickHouse => Settings::Clickhouse(options),
            Net::Cassandra => Settings::Cassandra(options),
            Net::Redis => Settings::Redis(options),
            Net::Mongo => Settings::Mongodb {
                options,
                auth_source: auth_source.into(),
            },
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Client {
    None,
    Pem { cert: PathBuf, key: PathBuf },
    Pfx { file: PathBuf },
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Binding {
    Disable,
    Prefer,
    Require,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    // Omit when absent to keep the JSON of existing profiles unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub settings: Settings,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Secrets {
    pub user: String,
    pub password: String,
    pub key_password: String,
}
impl Drop for Secrets {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.user.zeroize();
        self.password.zeroize();
        self.key_password.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
struct Credential {
    fingerprint: [u8; 32],
    secrets: Secrets,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Config {
    databases: Vec<Profile>,
}

/// One configuration directory per window, shared by connections, preferences and tab recovery.
#[derive(Clone)]
pub struct Store(Option<PathBuf>);

impl Default for Store {
    fn default() -> Self {
        Self::new(std::env::home_dir())
    }
}

impl Store {
    pub fn new(home: Option<PathBuf>) -> Self {
        Self(home.map(|p| p.join(".config").join("dbhero")))
    }

    pub fn file(&self, name: &str) -> Result<PathBuf> {
        Ok(self.0.as_ref().context(tr::no_home())?.join(name))
    }

    pub fn list(&self) -> Result<Vec<Profile>> {
        Ok(load(&self.file("databases.json")?)?.databases)
    }

    pub fn save(&self, profile: &Profile, secrets: Secrets, previous: Option<Uuid>) -> Result<()> {
        profile.save_at(&self.file("databases.json")?, secrets, previous)
    }

    pub fn remove(&self, id: Uuid) -> Result<()> {
        update(&self.file("databases.json")?, |items| {
            let index = items
                .iter()
                .position(|p| p.id == id)
                .context(tr::connection_removed())?;
            items.remove(index).remove_secret()
        })
    }
}

fn load(path: &Path) -> Result<Config> {
    match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).context(tr::check_profiles()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e).context(tr::read_profiles()),
    }
}

fn update(path: &Path, change: impl FnOnce(&mut Vec<Profile>) -> Result<()>) -> Result<()> {
    let dir = path.parent().context(tr::config_path())?;
    fs::create_dir_all(dir)?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("databases.lock"))?;
    guard.lock()?;
    let mut config = load(path)?;
    change(&mut config.databases)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(file.as_file_mut(), &config)?;
    file.as_file_mut().sync_all()?;
    file.persist(path).context(tr::write_profiles())?;
    Ok(())
}

fn entry(id: Uuid) -> Result<keyring::Entry> {
    keyring::Entry::new("DB Hero", &id.to_string())
        .map_err(|_| anyhow::anyhow!(tr::vault_unavailable()))
}
impl Profile {
    pub fn new(name: String, settings: Settings) -> Self {
        Self {
            id: Uuid::new_v4(),
            name,
            preset: None,
            settings,
        }
    }
    pub fn driver(&self) -> usize {
        self.settings.driver_id()
    }
    fn needs_credentials(&self) -> bool {
        !matches!(
            &self.settings,
            Settings::Sqlite { .. }
                | Settings::Duckdb { .. }
                | Settings::Mssql(ServerOptions {
                    windows_auth: true,
                    ..
                })
        )
    }
    fn fingerprint(&self) -> Result<[u8; 32]> {
        Ok(Sha256::digest(serde_json::to_vec(&self.settings)?).into())
    }
    pub fn read_secrets(&self) -> Result<Secrets> {
        if !self.needs_credentials() {
            return Ok(Secrets::default());
        }
        let data = Zeroizing::new(
            entry(self.id)?
                .get_secret()
                .map_err(|_| anyhow::anyhow!(tr::unlock_vault()))?,
        );
        let cred: Credential =
            serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!(tr::read_credentials()))?;
        // Never send stored credentials to an endpoint changed outside DB Hero.
        ensure!(
            cred.fingerprint == self.fingerprint()?,
            tr::settings_changed()
        );
        Ok(cred.secrets)
    }

    fn save_at(&self, path: &Path, secrets: Secrets, previous: Option<Uuid>) -> Result<()> {
        // Stage under a fresh key. The previous credentials stay usable until the file commits.
        let mut old = None;
        let mut staged = false;
        let result = update(path, |items| {
            ensure!(
                !items.iter().any(|item| item.id == self.id),
                tr::connection_exists()
            );
            if let Some(id) = previous {
                let item = items
                    .iter_mut()
                    .find(|p| p.id == id)
                    .context(tr::connection_changed())?;
                old = Some(std::mem::replace(item, self.clone()));
            } else {
                items.push(self.clone());
            }
            if self.needs_credentials() {
                let data = Zeroizing::new(serde_json::to_vec(&Credential {
                    fingerprint: self.fingerprint()?,
                    secrets,
                })?);
                entry(self.id)?
                    .set_secret(&data)
                    .map_err(|_| anyhow::anyhow!(tr::save_credentials()))?;
                staged = true;
            }
            Ok(())
        });
        if result.is_err() && staged {
            let _ = self.remove_secret();
        }
        result?;
        if let Some(old) = old
            && old.remove_secret().is_err()
        {
            tracing::warn!("Не удалось удалить прежнюю запись системного хранилища");
        }
        Ok(())
    }
    fn remove_secret(&self) -> Result<()> {
        if self.needs_credentials() {
            match entry(self.id)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(_) => anyhow::bail!(tr::delete_credentials()),
            }
        }
        Ok(())
    }
}

impl Profile {
    pub fn prepare(&self, secrets: &Secrets) -> Result<dbhero_engine::Source> {
        use dbhero_engine::{
            Source,
            pg::{Identity, Options},
        };
        use postgres::config::ChannelBinding;
        match &self.settings {
            Settings::Sqlite { file } => Ok(Source::File(file.clone())),
            Settings::Duckdb { file } => Ok(Source::DuckDb(file.clone())),
            settings @ (Settings::Mongodb { .. }
            | Settings::Redis(_)
            | Settings::Cassandra(_)
            | Settings::Clickhouse(_)) => {
                let (options, auth_source) = settings.network().expect("network settings");
                let engine = dbhero_engine::drivers::Engine::from_id(settings.driver_id())
                    .expect("network driver id");
                match auth_source {
                    Some(auth_source) => engine.prepare_with_auth(
                        options,
                        &secrets.user,
                        &secrets.password,
                        auth_source,
                    ),
                    None => engine.prepare(options, &secrets.user, &secrets.password),
                }
            }
            settings @ (Settings::Mariadb(_) | Settings::Mysql(_) | Settings::Mssql(_)) => {
                let (options, _) = settings.network().expect("server settings");
                let engine = Engine::from_id(settings.driver_id()).expect("server driver id");
                options.prepare(engine, &secrets.user, &secrets.password)
            }
            Settings::Postgres {
                host,
                port,
                database,
                ssl_mode,
                ca,
                client,
                sni,
                hostaddr,
                application,
                connect_timeout,
                statement_timeout,
                keepalive,
                channel_binding,
            } => {
                let password = Zeroizing::new(secrets.key_password.clone());
                let identity = match client {
                    Client::None => Identity::None,
                    Client::Pem { cert, key } => Identity::Pem {
                        cert: cert.clone(),
                        key: key.clone(),
                        password,
                    },
                    Client::Pfx { file } => Identity::Pfx {
                        file: file.clone(),
                        password,
                    },
                };
                Options {
                    host: host.clone(),
                    port: *port,
                    db: database.clone(),
                    user: secrets.user.clone(),
                    password: secrets.password.clone(),
                    mode: *ssl_mode,
                    ca: ca.clone(),
                    identity,
                    sni: *sni,
                    hostaddr: *hostaddr,
                    app_name: application.clone(),
                    connect_timeout: *connect_timeout,
                    statement_timeout: *statement_timeout,
                    keepalive: *keepalive,
                    binding: match channel_binding {
                        Binding::Disable => ChannelBinding::Disable,
                        Binding::Prefer => ChannelBinding::Prefer,
                        Binding::Require => ChannelBinding::Require,
                    },
                }
                .prepare()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lab() -> Profile {
        Profile::new(
            "Стенд DB Hero".into(),
            Settings::Postgres {
                host: std::env::var("DB_HERO_PG_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
                port: 25432,
                database: "shop".into(),
                ssl_mode: Mode::Disable,
                ca: None,
                client: Client::None,
                sni: true,
                hostaddr: None,
                application: "DB Hero".into(),
                connect_timeout: 5,
                statement_timeout: 10000,
                keepalive: 300,
                channel_binding: Binding::Prefer,
            },
        )
    }

    #[test]
    fn profile_preset_roundtrip() -> Result<()> {
        let mut profile = lab();
        profile.preset = Some("cockroachdb".into());
        let json = serde_json::to_string(&profile)?;
        assert!(json.contains("\"preset\":\"cockroachdb\""));
        let back: Profile = serde_json::from_str(&json)?;
        assert_eq!(back.preset.as_deref(), Some("cockroachdb"));

        let plain = serde_json::to_value(lab())?;
        assert!(plain.get("preset").is_none());
        let legacy: Profile = serde_json::from_value(plain)?;
        assert_eq!(legacy.preset, None);
        Ok(())
    }

    #[test]
    fn settings_driver_ids_and_network_roundtrip() {
        use dbhero_engine::server::Tls;
        let o = ServerOptions {
            host: "db.test".into(),
            database: "app".into(),
            port: 1234,
            tls: Tls::VerifyFull,
            ca: None,
            connect_timeout: 6,
            statement_timeout: 8000,
            windows_auth: false,
            shared_memory: false,
        };
        for id in [3, 4, 6, 8, 9, 5, 7] {
            let settings = Settings::from_network(id, o.clone(), "admin").unwrap();
            assert_eq!(settings.driver_id(), id);
            let (got, auth) = settings.network().unwrap();
            assert_eq!(got.host, o.host);
            assert_eq!(got.port, o.port);
            assert_eq!(got.database, o.database);
            if id == 5 {
                assert_eq!(auth, Some("admin"));
            }
        }
        assert!(Settings::from_network(1, o.clone(), "").is_err());
        assert!(Settings::from_network(2, o.clone(), "").is_err());
        assert!(Settings::from_network(10, o, "").is_err());
        assert!(Settings::Sqlite { file: "x".into() }.network().is_none());
        let duck = Settings::Duckdb { file: "x".into() };
        assert_eq!(duck.driver_id(), 10);
        assert!(duck.network().is_none());
    }

    #[test]
    fn profile_json_shape_is_stable() -> Result<()> {
        use dbhero_engine::server::Tls;
        let o = ServerOptions {
            host: "db.test".into(),
            database: "app".into(),
            port: 1234,
            tls: Tls::VerifyFull,
            ca: None,
            connect_timeout: 6,
            statement_timeout: 8000,
            windows_auth: false,
            shared_memory: false,
        };
        let server = serde_json::json!({
            "host": "db.test",
            "port": 1234,
            "database": "app",
            "tls": "verify-full",
            "ca": null,
            "connect_timeout": 6,
            "statement_timeout": 8000
        });
        let flat = |driver: &str| {
            let mut value = server.clone();
            value
                .as_object_mut()
                .unwrap()
                .insert("driver".into(), driver.into());
            value
        };
        let cases = [
            (Settings::Mysql(o.clone()), flat("mysql")),
            (Settings::Mssql(o.clone()), flat("mssql")),
            (Settings::Mariadb(o.clone()), flat("mariadb")),
            (Settings::Clickhouse(o.clone()), flat("clickhouse")),
            (Settings::Cassandra(o.clone()), flat("cassandra")),
            (Settings::Redis(o.clone()), flat("redis")),
            (
                Settings::Mongodb {
                    options: o.clone(),
                    auth_source: "admin".into(),
                },
                serde_json::json!({
                    "driver": "mongodb",
                    "options": server,
                    "auth_source": "admin"
                }),
            ),
            (
                Settings::Sqlite {
                    file: "shop.sqlite".into(),
                },
                serde_json::json!({"driver": "sqlite", "file": "shop.sqlite"}),
            ),
            (
                Settings::Duckdb {
                    file: "analytics.duckdb".into(),
                },
                serde_json::json!({"driver": "duckdb", "file": "analytics.duckdb"}),
            ),
            (
                Settings::Postgres {
                    host: "pg.test".into(),
                    port: 5432,
                    database: "shop".into(),
                    ssl_mode: Mode::Disable,
                    ca: None,
                    client: Client::None,
                    sni: true,
                    hostaddr: None,
                    application: "DB Hero".into(),
                    connect_timeout: 5,
                    statement_timeout: 10000,
                    keepalive: 300,
                    channel_binding: Binding::Prefer,
                },
                serde_json::json!({
                    "driver": "postgres",
                    "host": "pg.test",
                    "port": 5432,
                    "database": "shop",
                    "ssl_mode": "disable",
                    "ca": null,
                    "client": {"type": "none"},
                    "sni": true,
                    "hostaddr": null,
                    "application": "DB Hero",
                    "connect_timeout": 5,
                    "statement_timeout": 10000,
                    "keepalive": 300,
                    "channel_binding": "prefer"
                }),
            ),
        ];
        for (settings, expected) in cases {
            assert_eq!(serde_json::to_value(&settings)?, expected);
            let roundtrip: Settings = serde_json::from_value(expected.clone())?;
            assert_eq!(serde_json::to_value(&roundtrip)?, expected);
        }
        let profile = Profile::new("One".into(), Settings::Redis(o));
        assert_eq!(
            serde_json::to_value(&profile)?,
            serde_json::json!({"id": profile.id, "name": "One", "settings": flat("redis")})
        );
        Ok(())
    }

    #[test]
    fn network_profiles_bind_driver_and_endpoint_without_login() -> Result<()> {
        use dbhero_engine::server::Tls;
        let o = ServerOptions {
            host: "one.test".into(),
            database: "team".into(),
            port: 1234,
            tls: Tls::VerifyFull,
            ca: None,
            connect_timeout: 6,
            statement_timeout: 8000,
            windows_auth: false,
            shared_memory: false,
        };
        let secrets = Secrets {
            user: "alice-private".into(),
            password: "pw-not-stored".into(),
            key_password: String::new(),
        };
        let mut ids = std::collections::HashSet::new();
        let mut keys = std::collections::HashSet::new();
        for (settings, driver) in [
            (Settings::Mysql(o.clone()), 3),
            (Settings::Mssql(o.clone()), 4),
            (Settings::Mariadb(o.clone()), 6),
            (Settings::Clickhouse(o.clone()), 8),
            (Settings::Cassandra(o.clone()), 9),
            (
                Settings::Redis(ServerOptions {
                    database: "2".into(),
                    ..o.clone()
                }),
                7,
            ),
            (
                Settings::Mongodb {
                    options: o.clone(),
                    auth_source: "admin".into(),
                },
                5,
            ),
        ] {
            let profile = Profile::new("One".into(), settings);
            let json = serde_json::to_string(&profile)?;
            assert!(
                !json.contains("alice-private")
                    && !json.contains("pw-not-stored")
                    && !json.contains("password")
            );
            let copy: Profile = serde_json::from_str(&json)?;
            assert_eq!(copy.driver(), driver);
            assert!(ids.insert(copy.fingerprint()?));
            let src = copy.prepare(&secrets)?;
            assert!(keys.insert(crate::history::source_key(&src)));
            assert_eq!(src.driver(), driver);
            let mut other = o.clone();
            other.host = "two.test".into();
            if driver == 7 {
                other.database = "2".into();
            }
            let src = if let Some(engine) = Engine::from_id(driver) {
                other.prepare(engine, &secrets.user, &secrets.password)?
            } else {
                dbhero_engine::drivers::Engine::from_id(driver)
                    .unwrap()
                    .prepare(&other, &secrets.user, &secrets.password)?
            };
            assert!(keys.insert(crate::history::source_key(&src)));
        }
        Ok(())
    }

    #[test]
    fn sql_server_login_and_integrated_profiles_keep_separate_credentials() -> Result<()> {
        let legacy = r#"{"driver":"mssql","host":"localhost","port":1433,"database":"sales","tls":"verify-full","ca":null,"connect_timeout":6,"statement_timeout":8000}"#;
        let original = Profile::new("MS".into(), serde_json::from_str(legacy)?);
        assert!(original.needs_credentials());
        assert_eq!(serde_json::to_string(&original.settings)?, legacy);
        let Settings::Mssql(mut options) = original.settings.clone() else {
            unreachable!()
        };
        assert!(!options.windows_auth && !options.shared_memory);
        assert!(options.prepare(Engine::Ms, "", "").is_err());
        options.windows_auth = true;
        let integrated = Profile::new("MS".into(), Settings::Mssql(options.clone()));
        assert!(!integrated.needs_credentials());
        assert!(integrated.read_secrets()?.user.is_empty());
        assert_ne!(original.fingerprint()?, integrated.fingerprint()?);
        assert!(options.prepare(Engine::Mysql, "user", "password").is_err());
        assert_eq!(
            integrated.prepare(&Secrets::default()).is_ok(),
            cfg!(windows)
        );
        options.shared_memory = true;
        options.tls = dbhero_engine::server::Tls::Disable;
        let local = Profile::new("Local".into(), Settings::Mssql(options));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("databases.json");
        local.save_at(&path, Secrets::default(), None)?;
        let restored = load(&path)?.databases.remove(0);
        assert!(!restored.needs_credentials());
        assert_ne!(restored.fingerprint()?, integrated.fingerprint()?);
        assert_eq!(restored.fingerprint()?, local.fingerprint()?);
        assert!(matches!(
            restored.settings,
            Settings::Mssql(ServerOptions {
                windows_auth: true,
                shared_memory: true,
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn duckdb_profile_is_a_file_source_with_its_own_history() -> Result<()> {
        use dbhero_engine::Source;
        let p = Profile::new(
            "analytics".into(),
            Settings::Duckdb {
                file: "analytics.duckdb".into(),
            },
        );
        assert!(!p.needs_credentials());
        let json = serde_json::to_value(&p)?;
        assert_eq!(json["settings"]["driver"], "duckdb");
        let copy: Profile = serde_json::from_value(json)?;
        assert_eq!(copy.driver(), 10);
        let src = copy.prepare(&Secrets::default())?;
        assert!(matches!(&src, Source::DuckDb(file) if file.ends_with("analytics.duckdb")));
        assert_eq!(src.driver(), 10);
        assert_ne!(
            crate::history::source_key(&src),
            crate::history::source_key(&Source::File("analytics.duckdb".into()))
        );
        Ok(())
    }

    #[test]
    fn sqlite_profiles_roundtrip_and_bad_config_is_preserved() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("databases.json");
        let p = Profile::new(
            "data".into(),
            Settings::Sqlite {
                file: "shop.sqlite".into(),
            },
        );
        p.save_at(&path, Secrets::default(), None)?;
        assert_eq!(load(&path)?.databases[0].id, p.id);
        fs::write(&path, "{bad")?;
        assert!(p.save_at(&path, Secrets::default(), None).is_err());
        assert_eq!(fs::read_to_string(path)?, "{bad");
        Ok(())
    }

    #[test]
    #[ignore = "Uses a disposable entry in the native credential store"]
    fn native_credentials() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("databases.json");
        let p = lab();
        let data = || Secrets {
            user: "test-private-user".into(),
            password: "Секрет☀".into(),
            key_password: "private-key-pass".into(),
        };
        p.save_at(&path, data(), None)?;
        let check = (|| -> Result<()> {
            let json = fs::read_to_string(&path)?;
            for text in [
                "test-private-user",
                "Секрет☀",
                "private-key-pass",
                "password",
                "user",
            ] {
                ensure!(!json.contains(text), "Found a secret in the configuration");
            }
            let mut item = load(&path)?.databases.remove(0);
            let restored = item.read_secrets()?;
            ensure!(
                restored.user == data().user
                    && restored.password == data().password
                    && restored.key_password == data().key_password
            );
            if let Settings::Postgres { host, .. } = &mut item.settings {
                *host = "invalid.test".to_owned();
            }
            ensure!(item.read_secrets().is_err());
            Ok(())
        })();
        p.remove_secret()?;
        ensure!(matches!(
            entry(p.id)?.get_secret(),
            Err(keyring::Error::NoEntry)
        ));
        check
    }

    #[test]
    #[ignore = "Provision the local test profile with credentials from the environment"]
    fn provision_lab() -> Result<()> {
        let p = lab();
        ensure!(
            !Store::default()
                .list()?
                .iter()
                .any(|item| item.name == p.name),
            "Профиль уже существует"
        );
        let secrets = Secrets {
            user: std::env::var("DB_HERO_PG_USER")?,
            password: std::env::var("DB_HERO_PG_PASSWORD")?,
            key_password: String::new(),
        };
        dbhero_engine::pg::check(&p.prepare(&secrets)?)?;
        Store::default().save(&p, secrets, None)?;
        dbhero_engine::pg::check(&p.prepare(&p.read_secrets()?)?)?;
        Ok(())
    }
}
