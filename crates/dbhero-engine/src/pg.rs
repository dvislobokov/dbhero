use super::*;
use dbhero_core::i18n as tr;
use postgres::{
    Client, SimpleQueryMessage,
    config::{ChannelBinding, SslMode},
};
use tokio_postgres::Config;
mod console;
pub(super) use console::Console;
use std::{net::IpAddr, sync::Arc};
use tokio_postgres_rustls::MakeRustlsConnect;
mod tls;
pub use tls::{Identity, Mode};

pub struct Options {
    pub host: String,
    pub port: u16,
    pub db: String,
    pub user: String,
    pub password: String,
    pub mode: Mode,
    pub ca: Option<PathBuf>,
    pub identity: Identity,
    pub sni: bool,
    pub hostaddr: Option<IpAddr>,
    pub app_name: String,
    pub connect_timeout: u32,
    pub statement_timeout: u32,
    pub keepalive: u32,
    pub binding: ChannelBinding,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            host: "localhost".into(),
            port: 5432,
            db: "postgres".into(),
            user: "postgres".into(),
            password: String::new(),
            mode: Mode::VerifyFull,
            ca: None,
            identity: Identity::None,
            sni: true,
            hostaddr: None,
            app_name: "DB Hero".into(),
            connect_timeout: 5,
            statement_timeout: 10000,
            keepalive: 300,
            binding: ChannelBinding::Prefer,
        }
    }
}

pub struct Profile {
    config: Config,
    endpoint: String,
    mode: Mode,
    connector: Option<MakeRustlsConnect>,
}
impl Profile {
    pub(super) fn in_database(&self, database: &str) -> Source {
        let mut config = self.config.clone();
        config.dbname(database);
        Source::Postgres(Arc::new(Self {
            config,
            endpoint: self.endpoint.clone(),
            mode: self.mode,
            connector: self.connector.clone(),
        }))
    }
    pub fn hash_source(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        hash.update(format!(
            "pg:{:?}:{:?}:{:?}:{:?}:{:?}",
            self.config.get_hosts(),
            self.config.get_hostaddrs(),
            self.config.get_ports(),
            self.config.get_dbname(),
            self.config.get_user()
        ));
    }

    pub fn endpoint(&self) -> String {
        self.endpoint.clone()
    }
    pub fn name(&self) -> &str {
        self.config.get_dbname().unwrap_or_default()
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
}
impl Options {
    pub fn prepare(self) -> Result<Source> {
        ensure!(
            !self.host.is_empty() && !self.user.is_empty() && !self.db.is_empty(),
            tr::required_fields()
        );
        ensure!(self.port > 0, tr::port_range());
        ensure!(self.connect_timeout > 0, tr::timeout_positive());
        ensure!(
            self.statement_timeout <= i32::MAX as u32,
            tr::timeout_large()
        );
        ensure!(
            self.binding != ChannelBinding::Require
                || matches!(self.mode, Mode::Require | Mode::VerifyCa | Mode::VerifyFull),
            tr::binding_tls()
        );
        let mut config = Config::new();
        config
            .host(&self.host)
            .port(self.port)
            .dbname(&self.db)
            .user(&self.user)
            .application_name(&self.app_name)
            .connect_timeout(Duration::from_secs(self.connect_timeout.into()))
            .options(format!("-c statement_timeout={}", self.statement_timeout))
            .channel_binding(self.binding)
            .keepalives(self.keepalive > 0);
        if self.keepalive > 0 {
            config.keepalives_idle(Duration::from_secs(self.keepalive.into()));
        }
        if let Some(ip) = self.hostaddr {
            config.hostaddr(ip);
        }
        if !self.password.is_empty() {
            config.password(self.password);
        }
        let connector = tls::build(self.mode, self.ca.as_deref(), self.identity, self.sni)?;
        Ok(Source::Postgres(Arc::new(Profile {
            config,
            endpoint: format!("{}:{}", self.host, self.port),
            mode: self.mode,
            connector,
        })))
    }
}
pub(super) fn connect(src: &Source) -> Result<Client> {
    let Source::Postgres(profile) = src else {
        bail!(tr::expect_pg())
    };
    // Catalog reads and table previews keep their read-only default. A console
    // uses the login's own transaction settings.
    let mut config = postgres::Config::from(profile.config.clone());
    config.options(&format!(
        "-c default_transaction_read_only=on {}",
        profile.config.get_options().unwrap_or_default()
    ));
    tracing::debug!(sslmode = profile.mode.name(), "Подключение PostgreSQL");
    if matches!(profile.mode, Mode::Disable | Mode::Allow) {
        match config.ssl_mode(SslMode::Disable).connect(postgres::NoTls) {
            Ok(client) => return Ok(client),
            // Retry only when the server rejects the non-TLS connection, never on a bad password.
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
    Ok(config.connect(tls)?)
}

pub fn check(source: &Source) -> Result<String> {
    let mut client = connect(source)?;
    let row = client.query_one(
        "SELECT ssl, version, cipher, client_dn IS NOT NULL
         FROM pg_catalog.pg_stat_ssl WHERE pid = pg_backend_pid()",
        &[],
    )?;
    if !row.try_get::<_, bool>(0)? {
        return Ok(tr::no_tls().into());
    }
    Ok(format!(
        "{} · {}{}",
        row.try_get::<_, String>(1)?,
        row.try_get::<_, String>(2)?,
        if row.try_get(3)? {
            tr::using_cert()
        } else {
            ""
        }
    ))
}
pub(super) fn namespace(
    tx: &mut postgres::Transaction<'_>,
    schema: Option<&str>,
) -> Result<Namespace> {
    if let Some(schema) = schema {
        // quote_ident and a parameter keep even commas and quotes inside a single schema.
        tx.query_one(
            "SELECT pg_catalog.set_config('search_path',pg_catalog.quote_ident($1),true)",
            &[&schema],
        )?;
    }
    let row = tx.query_one(
        "SELECT pg_catalog.current_database()::text,pg_catalog.current_schema()::text,
        pg_catalog.current_setting('search_path'),pg_catalog.current_schemas(true)::text[]",
        &[],
    )?;
    let ns = Namespace {
        database: row.try_get(0)?,
        current: row.try_get(1)?,
        configured: row.try_get(2)?,
        path: row.try_get(3)?,
    };
    if let Some(requested) = schema {
        ensure!(
            ns.current.as_deref() == Some(requested),
            tr::schema_missing(requested)
        );
    }
    Ok(ns)
}

pub(super) fn register<'a>(
    source: &Source,
    client: &Client,
    cancel: &'a Cancel,
) -> Result<execution::Registration<'a>> {
    let Source::Postgres(p) = source else {
        bail!(tr::expect_pg())
    };
    let tls = p.connector.clone();
    let token = client.cancel_token();
    cancel.register(move || {
        let sent = match tls {
            Some(tls) => token.cancel_query(tls),
            None => token.cancel_query(postgres::NoTls),
        };
        if sent.is_err() {
            tracing::warn!("Could not send PostgreSQL cancellation");
        }
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn explain(src: &Source, sql: &str, analyze: bool) -> Result<serde_json::Value> {
    plan(src, &sql.into(), analyze, &Cancel::default()).map(|r| r.0)
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn plan(
    src: &Source,
    request: &Read,
    analyze: bool,
    cancel: &Cancel,
) -> Result<(serde_json::Value, Namespace)> {
    let sql = request.text();
    let mut client = connect(src)?;
    let _registration = register(src, &client, cancel)?;
    let mut tx = client.build_transaction().read_only(true).start()?;
    let ns = namespace(&mut tx, request.schema.as_deref())?;
    ns.check(request)?;
    cancel.check()?;
    // Validate a single selectable statement. Plan the original query without the preview LIMIT.
    let statement = tx.prepare(&format!("SELECT * FROM (\n{sql}\n) AS db_hero_check"))?;
    ensure!(statement.params().is_empty(), tr::missing_parameters());
    let options = if analyze {
        "ANALYZE, BUFFERS, FORMAT JSON"
    } else {
        "FORMAT JSON"
    };
    let row = tx.query_one(&format!("EXPLAIN ({options}) {sql}"), &[])?;
    tx.rollback()?;
    Ok((row.try_get(0)?, ns))
}

fn temporal(ty: &postgres::types::Type) -> Option<Temporal> {
    use postgres::types::Type;
    match *ty {
        Type::DATE => Some(Temporal::Date),
        Type::TIME => Some(Temporal::Time),
        Type::TIMETZ => Some(Temporal::TimeWithZone),
        Type::TIMESTAMP => Some(Temporal::Timestamp),
        Type::TIMESTAMPTZ => Some(Temporal::TimestampWithZone),
        _ => None,
    }
}

fn kind(ty: &postgres::types::Type) -> Kind {
    use postgres::types::Type;
    match *ty {
        Type::BOOL => Kind::Bool,
        Type::BYTEA => Kind::Binary,
        Type::INT2 | Type::INT4 | Type::INT8 | Type::FLOAT4 | Type::FLOAT8 | Type::NUMERIC => {
            Kind::Number
        }
        _ => Kind::Text,
    }
}

pub(super) fn scan(
    src: &Source,
    read: &Read,
    preview: bool,
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<Namespace> {
    let mut client = connect(src)?;
    let _registration = register(src, &client, cancel)?;
    let mut tx = client.build_transaction().read_only(true).start()?;
    let ns = namespace(&mut tx, read.schema.as_deref())?;
    ns.check(read)?;
    cancel.check()?;
    let text = read.text();
    let mut select = format!("SELECT * FROM (\n{text}\n) AS db_hero_result");
    if preview {
        select.push_str(&format!(" LIMIT {} OFFSET {}", read.limit + 1, read.offset));
    }
    // Parse a single read-only SELECT and get its types before using text results.
    let statement = tx.prepare(&select)?;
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
    cancel.check()?;
    if !preview {
        tx.execute(
            &format!("DECLARE dbhero_rows NO SCROLL CURSOR FOR {select}"),
            &[],
        )?;
    }
    loop {
        cancel.check()?;
        let batch = if preview {
            &select
        } else {
            "FETCH FORWARD 128 FROM dbhero_rows"
        };
        let mut fetched = 0;
        for msg in tx.simple_query(batch)? {
            if let SimpleQueryMessage::Row(row) = msg {
                let mut cells = Vec::with_capacity(row.len());
                for (i, column) in statement.columns().iter().enumerate() {
                    let kind = kind(column.type_());
                    cells.push(match row.try_get(i)? {
                        Some(value) => Cell::new(value, kind),
                        None => Cell::new("NULL", Kind::Null),
                    });
                }
                sink.row(cells)?;
                fetched += 1;
            }
        }
        if preview || fetched < 128 {
            break;
        }
    }
    tx.rollback()?;
    Ok(ns)
}

fn relation(schema: &str, name: String, kind: &str) -> Table {
    Table {
        schema: schema.into(),
        name,
        view: matches!(kind, "v" | "m"),
        transactional: matches!(kind, "r" | "p")
            && !matches!(schema, "pg_catalog" | "information_schema"),
        relation: match kind {
            "v" => "Views",
            "m" => "Materialized views",
            "f" => "Foreign tables",
            "p" => "Partitioned tables",
            _ => "Tables",
        },
        ..Default::default()
    }
}

pub(super) fn catalog(src: &Source, cancel: &Cancel) -> Result<Catalog> {
    let mut client = connect(src)?;
    let _guard = register(src, &client, cancel)?;
    let mut tx = client.build_transaction().read_only(true).start()?;
    let mut out = Catalog {
        namespace: namespace(&mut tx, None)?,
        ..Default::default()
    };
    {
        let mut probe = tx.transaction()?;
        out.monitoring = stats::Access::detect(&mut probe).unwrap_or_default();
        probe.rollback()?;
    }
    // Managed servers can hide pg_database. The current database must still
    // open when the role cannot enumerate its neighbours.
    {
        let mut probe = tx.transaction()?;
        let siblings = probe.query(
            "SELECT datname::text FROM pg_catalog.pg_database
         WHERE datallowconn AND NOT datistemplate AND datname <> pg_catalog.current_database()
           AND pg_catalog.has_database_privilege(oid,'CONNECT') ORDER BY datname",
            &[],
        );
        probe.rollback()?;
        match siblings {
            Ok(rows) => {
                out.siblings = rows
                    .into_iter()
                    .map(|row| row.try_get(0))
                    .collect::<Result<_, _>>()?
            }
            Err(e) if e.code() == Some(&postgres::error::SqlState::INSUFFICIENT_PRIVILEGE) => {}
            Err(e) => return Err(e.into()),
        }
    }
    cancel.check()?;
    let rows = tx
        .query(
            "SELECT n.nspname, c.relname, c.relkind::text
         FROM pg_catalog.pg_namespace n LEFT JOIN pg_catalog.pg_class c
           ON c.relnamespace=n.oid AND c.relkind IN ('r','p','v','m','f')
          AND pg_catalog.has_table_privilege(c.oid,'SELECT')
         WHERE (n.nspname !~ '^pg_' OR n.nspname = 'pg_catalog')
           AND pg_catalog.has_schema_privilege(n.oid,'USAGE')
         ORDER BY n.nspname IN ('pg_catalog','information_schema'), n.nspname,
                  c.relkind='r' DESC, c.relkind, c.relname",
            &[],
        )
        .map_err(|error| {
            if error.as_db_error().is_some() {
                anyhow::Error::new(error).context(CatalogUnavailable(out.namespace.clone()))
            } else {
                error.into()
            }
        })?;
    for row in rows {
        let schema: String = row.try_get(0)?;
        if out.schemas.last() != Some(&schema) {
            out.schemas.push(schema.clone());
        }
        if let Some(name) = row.try_get(1)? {
            out.tables.push(relation(&schema, name, row.try_get(2)?));
        }
    }
    tx.rollback()?;
    Ok(out)
}

pub(super) fn describe(src: &Source, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
    let mut client = connect(src)?;
    let _guard = register(src, &client, cancel)?;
    let mut tx = client.build_transaction().read_only(true).start()?;
    tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
    let row = tx.query_one(
        "SELECT c.oid,c.relkind::text,coalesce(obj_description(c.oid,'pg_class'),'') FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
       WHERE n.nspname=$1 AND c.relname=$2 AND has_table_privilege(c.oid,'SELECT')",
        &[&schema, &name],
    )?;
    let id: u32 = row.try_get(0)?;
    let mut t = relation(schema, name.into(), row.try_get(1)?);
    t.comment = row.try_get(2)?;
    if t.view {
        t.ddl = tx
            .query_one("SELECT pg_get_viewdef($1::oid,true)", &[&id])?
            .try_get(0)?;
    }
    cancel.check()?;
    // Read metadata for this relation only, including references from other schemas.
    for r in tx.query(
        "WITH RECURSIVE field_type(attnum, oid, required, defaulted) AS (
            SELECT attnum,atttypid,attnotnull,atthasdef OR attidentity <> ''
            FROM pg_attribute WHERE attrelid=$1 AND attnum>0 AND NOT attisdropped
            UNION ALL
            SELECT f.attnum,d.typbasetype,f.required OR d.typnotnull,f.defaulted OR d.typdefault IS NOT NULL
            FROM field_type f JOIN pg_type d ON d.oid=f.oid WHERE d.typtype='d'
         )
         SELECT a.attname,format_type(a.atttypid,a.atttypmod) ||
            CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END ||
            coalesce(' DEFAULT '||pg_get_expr(d.adbin,d.adrelid),'') ||
            CASE WHEN EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid=a.attrelid AND i.indisprimary AND a.attnum=ANY(i.indkey))
                 THEN ' · PK' ELSE '' END || coalesce(' · '||col_description(a.attrelid,a.attnum),''),
            format_type(a.atttypid,a.atttypmod), NOT f.required, a.attgenerated <> '' OR a.attidentity = 'a',
            f.defaulted, base.oid IN ('json'::regtype, 'jsonb'::regtype),
            CASE WHEN base.typtype='e' THEN ARRAY(
                SELECT e.enumlabel::text FROM pg_enum e WHERE e.enumtypid=base.oid ORDER BY e.enumsortorder
            ) END
         FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum
         JOIN field_type f ON f.attnum=a.attnum
         JOIN pg_type base ON base.oid=f.oid AND base.typtype <> 'd'
         WHERE a.attrelid=$1 AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",&[&id])?{
        let editor = if let Some(labels) = r.try_get::<_, Option<Vec<String>>>(7)? {
            edit::Editor::Enum(labels.into())
        } else if r.try_get::<_, bool>(6)? {
            edit::Editor::Json(edit::JsonRoot::Any)
        } else {
            edit::Editor::Plain
        };
        t.fields.push(edit::Field {
            name: r.try_get(0)?, ty: r.try_get(2)?, nullable: r.try_get(3)?,
            generated: r.try_get(4)?, defaulted: r.try_get(5)?, editor,
        });
        t.add(COL,r.try_get(0)?,r.try_get(1)?)
    }
    for r in tx.query(
        "SELECT k.conrelid=$1,k.confrelid=$1,k.contype::text,k.conname,pg_get_constraintdef(k.oid),
                n.nspname,c.relname,fn.nspname,fc.relname,
                ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY AS key(num,i)
                     JOIN pg_attribute a ON a.attrelid=k.conrelid AND a.attnum=key.num ORDER BY key.i),
                ARRAY(SELECT a.attname::text FROM unnest(k.confkey) WITH ORDINALITY AS key(num,i)
                     JOIN pg_attribute a ON a.attrelid=k.confrelid AND a.attnum=key.num ORDER BY key.i)
         FROM pg_constraint k JOIN pg_class c ON c.oid=k.conrelid JOIN pg_namespace n ON n.oid=c.relnamespace
         LEFT JOIN pg_class fc ON fc.oid=k.confrelid LEFT JOIN pg_namespace fn ON fn.oid=fc.relnamespace
         WHERE k.conrelid=$1 OR (k.contype='f' AND k.confrelid=$1) ORDER BY k.conname",&[&id])?{
        let detail:String=r.try_get(4)?;
        let name:String=r.try_get(3)?;
        let kind:&str=r.try_get(2)?;
        let local:Vec<String>=r.try_get(9)?;
        let foreign:Vec<String>=r.try_get(10)?;
        if r.try_get(0)?{
            if kind=="p" {t.primary=local.clone();}
            if kind=="f" {
                t.links.push(Link{name:name.clone(),incoming:false,schema:r.try_get(7)?,table:r.try_get(8)?,columns:local.iter().cloned().zip(foreign.iter().cloned()).collect()});
            }
            t.add(match kind {"f"=>FK,"p"|"u"=>KEY,_=>CHECK},name.clone(),detail.clone());
        }
        if kind=="f" && r.try_get::<_,bool>(1)? {
            let schema:String=r.try_get(5)?;
            let table:String=r.try_get(6)?;
            t.add(REFS,format!("{schema}.{table} · {name}"),detail);
            t.links.push(Link{name,incoming:true,schema,table,columns:foreign.into_iter().zip(local).collect()});
        }
    }
    for r in tx.query("SELECT relname,pg_get_indexdef(indexrelid) FROM pg_index JOIN pg_class ON oid=indexrelid WHERE indrelid=$1 ORDER BY relname",&[&id])?{
        t.add(IDX,r.try_get(0)?,r.try_get(1)?)
    }
    for r in tx.query("SELECT tgname,pg_get_triggerdef(oid) FROM pg_trigger WHERE NOT tgisinternal AND tgrelid=$1 ORDER BY tgname",&[&id])?{
        t.add(TRIGGER,r.try_get(0)?,r.try_get(1)?)
    }
    tx.rollback()?;
    t.loaded = true;
    Ok(t)
}
