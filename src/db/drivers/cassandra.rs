//! CQL native protocol. Metadata and table tabs share a read pool. Each
//! console owns a separate session so USE cannot change another tab.
use super::*;
use crate::editor::context;
use scylla::{
    client::{
        PoolSize, execution_profile::ExecutionProfile, session::Session,
        session_builder::SessionBuilder,
    },
    frame::response::result::{ColumnType, NativeType},
    policies::{host_filter::AllowListHostFilter, retry::FallthroughRetryPolicy},
    response::PagingState,
    statement::unprepared::Statement,
    value::{CqlValue, Row},
};
use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddr,
    num::NonZeroUsize,
    ops::ControlFlow,
    sync::Mutex,
};

mod metadata;
#[cfg(test)]
mod tests;
mod value;

pub(super) type Pool = tokio::sync::OnceCell<Arc<Session>>;

pub(super) struct Client {
    profile: Arc<Profile>,
    console: Option<Arc<Session>>,
}

// Opaque native tokens are scoped to one generated request. Never serialize
// them or pass one to a different table, filter or connection.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cursors(Arc<Mutex<BTreeMap<usize, PagingState>>>);
impl Cursors {
    fn before(&self, offset: usize) -> (usize, PagingState) {
        self.0
            .lock()
            .unwrap()
            .range(..=offset)
            .next_back()
            .map(|(&at, state)| (at, state.clone()))
            .unwrap_or((0, PagingState::start()))
    }

    fn remember(&self, offset: usize, state: PagingState) {
        let mut states = self.0.lock().unwrap();
        states.insert(offset, state);
        if states.len() > 128 {
            states.pop_first();
        }
    }
}

impl Client {
    pub fn new(profile: Arc<Profile>) -> Self {
        Self {
            profile,
            console: None,
        }
    }

    async fn open(p: &Profile) -> Result<Arc<Session>> {
        tokio::time::timeout(p.options.connect_time(), Self::connect_endpoint(p)).await?
    }

    async fn connect_endpoint(p: &Profile) -> Result<Arc<Session>> {
        let o = &p.options;
        let endpoint = tokio::net::lookup_host(p.endpoint())
            .await?
            .min_by_key(|a| a.is_ipv6())
            .context(tr::required_fields())?;
        let policy = ExecutionProfile::builder()
            .request_timeout(o.statement_time())
            .retry_policy(Arc::new(FallthroughRetryPolicy::new()))
            .build()
            .into_handle();
        let mut builder = SessionBuilder::new()
            .known_node_addr(endpoint)
            .disallow_shard_aware_port(true)
            .pool_size(PoolSize::PerHost(NonZeroUsize::MIN))
            .connection_timeout(o.connect_time())
            .fetch_schema_metadata(false)
            .default_execution_profile_handle(policy)
            .tls_context(tls::for_endpoint(o)?);
        if !p.user.is_empty() {
            builder = builder.user(p.user.as_str(), p.password.as_str());
        }
        // The metadata connection goes to the contact point. Data pools use
        // system.local.rpc_address, which can be a private address behind a
        // forwarded port. Map only the coordinator back to the contact point.
        // Never dial a different address supplied by the cluster.
        let routed = |advertised: SocketAddr| -> Result<_> {
            let hosts = AllowListHostFilter::new([advertised])?;
            Ok(builder
                .clone()
                .host_filter(Arc::new(hosts))
                .address_translator(Arc::new(HashMap::from([(advertised, endpoint)]))))
        };
        let mut session = routed(endpoint)?.build().await?;
        let state = session.get_cluster_state();
        let nodes = state.get_nodes_info();
        if !nodes.iter().any(|n| n.is_enabled()) {
            let first = nodes.first().context(tr::cql_metadata())?;
            let address =
                |n: &scylla::cluster::Node| SocketAddr::new(n.address.ip(), n.address.port());
            session = routed(address(first))?.build().await?;
            if nodes.len() > 1 {
                // Metadata order does not identify the node behind a tunnel.
                let (id,) = session
                    .query_unpaged("SELECT host_id FROM system.local", ())
                    .await?
                    .into_rows_result()?
                    .single_row::<(uuid::Uuid,)>()?;
                if id != first.host_id {
                    let local = state.get_node_by_host_id(id).context(tr::cql_metadata())?;
                    session = routed(address(local))?.build().await?;
                }
            }
        }
        session.use_keyspace(o.database.clone(), true).await?;
        Ok(Arc::new(session))
    }

    fn session(&self) -> Result<Arc<Session>> {
        if let Some(session) = &self.console {
            return Ok(session.clone());
        }
        let pool = self.profile.state::<Pool>();
        Ok(runtime()?
            .block_on(pool.get_or_try_init(|| Self::open(&self.profile)))?
            .clone())
    }

    fn namespace(&self) -> Result<Namespace> {
        let name = self
            .session()?
            .get_keyspace()
            .context(tr::context_changed())?;
        Ok(Namespace::fixed((*name).clone(), (*name).clone()))
    }

    /// The preview reads one extra row to establish whether Next is available.
    /// Full exports and console snapshots consume pages until the server stops.
    fn execute(
        &self,
        sql: &str,
        preview: Option<&Read>,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        cancel.check()?;
        let session = self.session()?;
        let mut stmt = Statement::new(sql);
        stmt.set_page_size(preview.map_or(512, |r| r.limit.clamp(1, 1000)) as i32);
        let offset = preview.map_or(0, |r| r.offset);
        let end = preview.map_or(usize::MAX, |r| {
            r.offset.saturating_add(r.limit).saturating_add(1)
        });
        let cache = preview.and_then(|r| r.browse.as_ref()?.cql.as_ref());
        let (mut index, mut state) =
            cache.map_or_else(|| (0, PagingState::start()), |c| c.before(offset));
        let mut first = true;
        loop {
            let (response, next) = runtime()?.block_on(async {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => bail!(tr::query_cancelled()),
                    result = session.query_single_page(stmt.clone(), (), state) => Ok(result?),
                }
            })?;
            if !response.is_rows() {
                return Ok(());
            }
            let rows = response.into_rows_result()?;
            if first {
                let specs = rows.column_specs();
                sink.columns(specs.as_slice().iter().map(|c| c.name().into()).collect())?;
                sink.temporal_columns(
                    specs
                        .as_slice()
                        .iter()
                        .map(|c| match c.typ() {
                            ColumnType::Native(NativeType::Date) => Some(Temporal::Date),
                            ColumnType::Native(NativeType::Time) => Some(Temporal::Time),
                            ColumnType::Native(NativeType::Timestamp) => {
                                Some(Temporal::TimestampWithZone)
                            }
                            _ => None,
                        })
                        .collect(),
                );
                first = false;
            }
            for row in rows.rows::<Row>()? {
                cancel.check()?;
                let row = row?;
                if index >= offset {
                    sink.row(row.columns.into_iter().map(value::cell).collect())?;
                }
                index += 1;
                if index >= end {
                    return Ok(());
                }
            }
            match next.into_paging_control_flow() {
                ControlFlow::Break(()) => break,
                ControlFlow::Continue(next) => {
                    if let Some(cache) = cache {
                        cache.remember(index, next.clone());
                    }
                    state = next;
                }
            }
        }
        Ok(())
    }
}

impl super::Connection for Client {
    fn check(&mut self) -> Result<String> {
        let [version, cluster] = self
            .query(
                "SELECT release_version, cluster_name FROM system.local",
                &Cancel::default(),
            )?
            .pop()
            .context(tr::context_changed())?;
        Ok(format!("Apache Cassandra {version} · {cluster}"))
    }

    fn catalog(&mut self, cancel: &Cancel) -> Result<Catalog> {
        let ns = self.namespace()?;
        ensure!(
            ns.database == self.profile.options.database,
            tr::context_changed()
        );
        self.load_catalog(ns.clone(), cancel)
            .map_err(|e| e.context(CatalogUnavailable(ns)))
    }
    fn describe(&mut self, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
        self.table_details(schema, name, cancel)
    }
    fn objects(
        &mut self,
        schema: &str,
        kind: Category,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>> {
        self.categories(schema, kind, offset, cancel)
    }
    fn search(&mut self, prefix: &str, offset: i64, cancel: &Cancel) -> Result<Vec<search::Hit>> {
        self.find(prefix, offset, cancel)
    }
    fn symbols(&mut self) -> Result<Symbols> {
        self.completions()
    }
    fn columns(&mut self, tables: &[Relation]) -> Result<Vec<Columns>> {
        self.relation_columns(tables)
    }
    fn diagram(&mut self, ids: &[TableId]) -> Result<Metadata> {
        self.graph(ids)
    }
    fn routine_definition(&mut self, schema: &str, name: &str) -> Result<String> {
        self.definition("FUNCTION", schema, name, &Cancel::default())
    }
    fn object_definition(&mut self, object: &catalog::Object) -> Result<String> {
        let kind = match object.kind {
            Category::Types => "TYPE",
            Category::Aggregates => "AGGREGATE",
            Category::Functions => "FUNCTION",
            _ => return Ok(String::new()),
        };
        self.definition(kind, &object.schema, &object.name, &Cancel::default())
    }

    fn scan(
        &mut self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace> {
        let ns = self.namespace()?;
        ns.check(read)?;
        ensure!(
            read.browse.is_some() && read.text().starts_with("SELECT * FROM "),
            tr::cql_scan()
        );
        self.execute(read.text(), preview.then_some(read), cancel, sink)?;
        Ok(ns)
    }

    fn start_session(&mut self) -> Result<Namespace> {
        self.console = Some(runtime()?.block_on(Self::open(&self.profile))?);
        self.namespace()
    }
    fn closed(&self) -> bool {
        self.console.is_none()
    }
    fn run(
        &mut self,
        read: &Read,
        cancel: &Cancel,
        out: &mut Results,
        status: &mut Status,
    ) -> Result<()> {
        let sql = &read.sql;
        for span in context::segments(sql, Dialect::Cassandra) {
            self.execute(&sql[span], None, cancel, out)?;
            status.namespace = self.namespace()?;
            out.namespace = status.namespace.clone();
        }
        Ok(())
    }
}
