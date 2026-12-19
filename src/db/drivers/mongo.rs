//! MongoDB uses one logical session per console. Table reads and metadata
//! requests never borrow that session, even inside a transaction.
use super::*;
use crate::editor::context;
use bson::{Bson, Document, doc};
use mongodb::{
    Client as MongoClient, ClientSession,
    options::{ClientOptions, Credential, ServerAddress, Tls as MongoTls, TlsOptions},
};
use tokio::sync::{Mutex, mpsc};

mod metadata;
mod parse;
mod value;
pub(in crate::db) use value::request;
#[cfg(test)]
mod tests;

pub(super) type Pool = std::sync::OnceLock<MongoClient>;
type Session = Arc<Mutex<ClientSession>>;

pub(super) struct Client {
    profile: Arc<Profile>,
    database: String,
    session: Option<Session>,
}

fn check_write(reply: &Document) -> Result<()> {
    let error = reply
        .get_array("writeErrors")
        .ok()
        .and_then(|a| a.first())
        .and_then(Bson::as_document)
        .or_else(|| reply.get_document("writeConcernError").ok());
    if let Some(error) = error {
        // Preserve the server diagnosis, omit the echoed document.
        bail!(
            "MongoDB {} · {}",
            error.get_i32("code").unwrap_or_default(),
            error.get_str("errmsg").unwrap_or("write error")
        );
    }
    Ok(())
}

impl Client {
    pub fn new(profile: Arc<Profile>) -> Self {
        Self {
            database: profile.options.database.clone(),
            profile,
            session: None,
        }
    }

    fn pool(&self) -> Result<MongoClient> {
        let p = &self.profile;
        let pool = p.state::<Pool>();
        if let Some(client) = pool.get() {
            return Ok(client.clone());
        }
        let o = &p.options;
        let mut options = ClientOptions::default();
        options.hosts = vec![ServerAddress::Tcp {
            host: o.host.clone(),
            port: Some(o.port),
        }];
        // Stay on the endpoint selected by the user, including SSH forwards.
        options.direct_connection = Some(true);
        options.app_name = Some("DB Hero".into());
        options.connect_timeout = Some(o.connect_time());
        options.server_selection_timeout = Some(o.connect_time());
        options.max_pool_size = Some(6);
        options.retry_writes = Some(false);
        if !p.user.is_empty() {
            options.credential = Some(
                Credential::builder()
                    .username(p.user.as_str().to_owned())
                    .password(p.password.as_str().to_owned())
                    .source(p.auth_source.clone())
                    .build(),
            );
        }
        options.tls = Some(if o.tls == Tls::Disable {
            MongoTls::Disabled
        } else {
            MongoTls::Enabled(
                TlsOptions::builder()
                    .allow_invalid_certificates(o.tls == Tls::Require)
                    .ca_file_path(o.ca.clone())
                    .build(),
            )
        });
        let _entered = runtime()?.enter();
        let client = MongoClient::with_options(options)?;
        Ok(pool.get_or_init(|| client).clone())
    }
    fn namespace(&self) -> Namespace {
        Namespace::fixed(self.database.clone(), self.database.clone())
    }

    // Always poll MongoDB futures to completion. Cancelling a UI job drops
    // the receiver and detaches the task, never the driver's in-flight I/O.
    // The session lock prevents a second command from overtaking it.
    fn stream(
        &self,
        database: &str,
        mut command: Document,
        cancel: &Cancel,
        mut emit: impl FnMut(Document) -> Result<()>,
    ) -> Result<()> {
        cancel.check()?;
        ensure!(
            !database.is_empty() && !database.contains('\0'),
            tr::mongo_args()
        );
        let client = self.pool()?;
        let db = client.database(database);
        let session = self.session.clone();
        let timeout = self.profile.options.statement_time();
        let name = command.keys().next().context(tr::mongo_args())?.as_str();
        let cursor = matches!(
            name,
            "find"
                | "aggregate"
                | "listCollections"
                | "listIndexes"
                | "listSearchIndexes"
                | "listClusterCatalog"
                | "bulkWrite"
        );
        if cursor
            && !command.contains_key("maxTimeMS")
            && let Some(duration) = timeout
        {
            command.insert("maxTimeMS", duration.as_millis() as i64);
        }
        let (send, mut recv) = mpsc::channel::<Document>(4);
        runtime()?.block_on(async {
            let task = tokio::spawn(async move {
                let session = match session {
                    Some(s) => s,
                    None => Arc::new(Mutex::new(client.start_session().await?)),
                };
                let mut guard = session.lock().await;
                let session = &mut *guard;
                if send.is_closed() {
                    return Ok::<(), anyhow::Error>(());
                }
                if cursor {
                    let mut rows = db
                        .run_cursor_command(command)
                        .session(&mut *session)
                        .await?;
                    while let Some(row) = rows.next(session).await {
                        if send.send(row?).await.is_err() {
                            break;
                        }
                    }
                } else {
                    let row = db.run_command(command).session(session).await?;
                    check_write(&row)?;
                    let _ = send.send(row).await;
                }
                Ok(())
            });
            let work = async {
                while let Some(row) = recv.recv().await {
                    cancel.check()?;
                    emit(row)?;
                }
                task.await?
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => bail!(tr::query_cancelled()),
                result = async {
                    if let Some(duration) = timeout {
                        tokio::time::timeout(duration,work).await.context(tr::query_timeout())?
                    } else { work.await }
                } => result,
            }
        })
    }

    fn execute(
        &self,
        database: &str,
        command: Document,
        fields: &[String],
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<()> {
        let mut columns = (!fields.is_empty()).then(|| fields.to_vec());
        if let Some(keys) = &columns {
            sink.columns(value::header(keys))?;
        }
        self.stream(database, command, cancel, |row| {
            let keys = match &columns {
                Some(keys) => keys,
                None => {
                    let names = value::fields(&row);
                    sink.columns(value::header(&names))?;
                    columns.insert(names)
                }
            };
            sink.row(value::cells(keys, row))
        })?;
        if columns.is_none() {
            sink.columns(value::header(&[]))?;
        }
        Ok(())
    }

    fn ping(&self, cancel: &Cancel) -> Result<()> {
        self.stream(&self.database, doc! {"ping":1}, cancel, |_| Ok(()))
    }
}

impl super::Connection for Client {
    fn check(&mut self) -> Result<String> {
        self.ping(&Cancel::default())?;
        Ok(format!("MongoDB · {}", self.profile.endpoint()))
    }
    fn catalog(&mut self, cancel: &Cancel) -> Result<Catalog> {
        self.ping(cancel)?;
        self.load_catalog(cancel)
            .map_err(|e| e.context(CatalogUnavailable(self.namespace())))
    }
    fn describe(&mut self, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
        self.table_details(schema, name, cancel)
    }
    fn objects(
        &mut self,
        _: &str,
        _: Category,
        _: i64,
        _: &Cancel,
    ) -> Result<Vec<(String, String)>> {
        Ok(Vec::new())
    }
    fn search(&mut self, prefix: &str, offset: i64, cancel: &Cancel) -> Result<Vec<search::Hit>> {
        self.find(prefix, offset, cancel)
    }
    fn symbols(&mut self) -> Result<Symbols> {
        Ok(Symbols {
            path: vec![self.database.clone()],
            ..Default::default()
        })
    }
    fn columns(&mut self, tables: &[Relation]) -> Result<Vec<Columns>> {
        tables
            .iter()
            .map(|(db, coll)| self.sample(db, coll, &Cancel::default()))
            .collect()
    }
    fn diagram(&mut self, ids: &[TableId]) -> Result<Metadata> {
        self.graph(ids)
    }
    fn scan(
        &mut self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace> {
        let ns = self.namespace();
        ns.check(read)?;
        let browse = read.browse.as_ref().context(tr::mongo_scan())?;
        let parse::Action::Command {
            database: Some(database),
            mut command,
        } = parse::parse(read.text())?
        else {
            bail!(tr::mongo_scan())
        };
        ensure!(
            database == self.database && command.keys().next().is_some_and(|k| k == "find"),
            tr::mongo_scan()
        );
        if preview {
            command.insert("skip", i64::try_from(read.offset)?);
            command.insert("limit", i64::try_from(read.limit + 1)?);
        }
        self.execute(&database, command, &browse.document_fields, cancel, sink)?;
        Ok(ns)
    }
    fn start_session(&mut self) -> Result<Namespace> {
        self.ping(&Cancel::default())?;
        let client = self.pool()?;
        self.session = Some(Arc::new(Mutex::new(
            runtime()?.block_on(async { client.start_session().await })?,
        )));
        Ok(self.namespace())
    }
    fn closed(&self) -> bool {
        self.session.is_none()
    }
    fn run(
        &mut self,
        read: &Read,
        cancel: &Cancel,
        out: &mut Results,
        status: &mut Status,
    ) -> Result<()> {
        use parse::Action;
        for span in context::segments(&read.sql, Dialect::Mongo) {
            cancel.check()?;
            match parse::parse(&read.sql[span])? {
                Action::Use(db) => {
                    ensure!(!db.is_empty() && !db.contains('\0'), tr::mongo_args());
                    self.database = db;
                    status.namespace = self.namespace();
                    out.namespace = status.namespace.clone();
                }
                Action::Name => {
                    out.columns(vec![tr::database().into()])?;
                    out.row(vec![Cell::new(self.database.clone(), Kind::Text)])?;
                }
                action @ (Action::Start | Action::Commit | Action::Abort) => {
                    let session = self.session.as_ref().context(tr::console_disconnected())?;
                    runtime()?.block_on(async {
                        let mut s = session.lock().await;
                        match action {
                            Action::Start => s.start_transaction().await?,
                            Action::Commit => s.commit_transaction().await?,
                            _ => s.abort_transaction().await?,
                        }
                        status.transaction = matches!(action, Action::Start);
                        Ok::<_, anyhow::Error>(())
                    })?;
                }
                Action::Command { database, command } => {
                    self.execute(
                        database.as_deref().unwrap_or(&self.database),
                        command,
                        &[],
                        cancel,
                        out,
                    )?;
                }
            }
        }
        Ok(())
    }
}
