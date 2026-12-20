//! Request state belongs to a single execution, never to the shared connection profile.
use super::*;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Namespace {
    pub database: String,
    pub current: Option<String>,
    pub configured: String,
    pub path: Vec<String>,
}
impl Namespace {
    pub fn fixed(database: String, schema: String) -> Self {
        Self {
            database,
            configured: schema.clone(),
            current: Some(schema.clone()),
            path: vec![schema],
        }
    }
    pub fn check(&self, request: &Read) -> Result<()> {
        if let Some(selected) = &request.schema {
            ensure!(
                self.current.as_ref() == Some(selected),
                tr::schema_missing(selected)
            );
        }
        if let Some(expected) = &request.expected {
            ensure!(self == expected, tr::context_changed());
        }
        Ok(())
    }
    pub fn label(&self) -> String {
        self.result_label(None)
    }

    // A table tab reads an explicitly qualified relation. Its schema may
    // differ from the search path we must preserve for subsequent pages.
    pub fn result_label(&self, table_schema: Option<&str>) -> String {
        match table_schema.or(self.current.as_deref()) {
            Some(s) if self.database == s => self.database.clone(),
            schema => format!("{} · {}", self.database, schema.unwrap_or("—")),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Read {
    pub sql: String,
    pub schema: Option<String>,
    // Selecting the same schema again should override a manual SET search_path.
    pub schema_revision: u64,
    // Captured at execution. Replays must use the same search path.
    pub expected: Option<Namespace>,
    pub offset: usize,
    pub limit: usize,
    pub browse: Option<browse::Browse>,
    // Console requests carry the rows, never replayable user SQL.
    pub snapshot: Option<Arc<console::Snapshot>>,
}
impl Default for Read {
    fn default() -> Self {
        Self {
            sql: String::new(),
            schema: None,
            schema_revision: 0,
            expected: None,
            offset: 0,
            limit: LIMIT,
            browse: None,
            snapshot: None,
        }
    }
}
impl From<String> for Read {
    fn from(sql: String) -> Self {
        Self {
            sql,
            ..Self::default()
        }
    }
}
impl From<&str> for Read {
    fn from(sql: &str) -> Self {
        sql.to_owned().into()
    }
}
impl Read {
    pub fn text(&self) -> &str {
        self.sql.trim().trim_end_matches(';').trim_end()
    }
    pub fn end(&self) -> Result<usize> {
        self.offset
            .checked_add(self.limit)
            .and_then(|n| n.checked_add(1))
            .context(tr::invalid_page())
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.snapshot.is_some() || !self.text().is_empty(),
            tr::enter_sql()
        );
        ensure!(
            (1..=10_000).contains(&self.limit) && self.end()? <= i64::MAX as usize,
            tr::invalid_page()
        );
        Ok(())
    }
}

type Interrupt = Box<dyn FnOnce() + Send + 'static>;

#[derive(Clone, Default)]
pub struct Cancel {
    token: CancellationToken,
    interrupt: Arc<Mutex<Option<Interrupt>>>,
}
pub(super) struct Registration<'a> {
    cancel: &'a Cancel,
    done: std::sync::mpsc::Receiver<()>,
}
impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let pending = self.cancel.interrupt.lock().unwrap().take();
        // A control connection may still be sending KILL QUERY / CancelRequest
        // as the result arrives. Never let it cancel the next run on this session.
        // The worker waits here, not the UI thread that requested cancellation.
        if pending.is_none() {
            let _ = self.done.recv();
        }
    }
}
impl Cancel {
    pub(super) fn sqlite(&self, db: &Connection) -> Result<Registration<'_>> {
        let handle = db.get_interrupt_handle();
        let cancel = self.clone();
        db.progress_handler(2000, Some(move || cancel.requested()));
        self.register(move || handle.interrupt())
    }
    pub fn requested(&self) -> bool {
        self.token.is_cancelled()
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.requested(), tr::query_cancelled());
        Ok(())
    }
    pub async fn cancelled(&self) {
        self.token.cancelled().await;
    }
    pub fn request(&self) {
        self.token.cancel();
        if let Some(interrupt) = self.interrupt.lock().unwrap().take() {
            // The control connection can take seconds. Never open it on the UI thread.
            let _ = std::thread::Builder::new()
                .name("dbhero-cancel".into())
                .spawn(interrupt);
        }
    }
    pub(super) fn register(
        &self,
        interrupt: impl FnOnce() + Send + 'static,
    ) -> Result<Registration<'_>> {
        let mut slot = self.interrupt.lock().unwrap();
        self.check()?;
        let (finished, done) = std::sync::mpsc::channel();
        *slot = Some(Box::new(move || {
            interrupt();
            let _ = finished.send(());
        }));
        Ok(Registration { cancel: self, done })
    }
}

impl Source {
    #[cfg(any(test, feature = "test-support"))]
    pub fn query(&self, sql: &str) -> Result<Grid> {
        self.page(sql.into(), &Cancel::default())
    }
    pub fn page(&self, mut read: Read, cancel: &Cancel) -> Result<Grid> {
        crate::logging::operation(
            self,
            "query",
            || {
                let mut grid = Grid {
                    limit: read.limit,
                    ..Grid::default()
                };
                let namespace = self.scan(&read, true, cancel, &mut grid)?;
                read.expected = Some(namespace);
                grid.request = read;
                Ok(grid)
            },
            |g| g.rows.len(),
        )
    }
    pub fn scan(
        &self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace> {
        read.validate()?;
        cancel.check()?;
        if let Some(snapshot) = &read.snapshot {
            return snapshot.scan(read, preview, cancel, sink);
        }
        let result = match self {
            Self::Postgres(_) => pg::scan(self, read, preview, cancel, sink),
            Self::Server(profile) => profile.scan(read, preview, cancel, sink),
            Self::Driver(p) => p.connect()?.scan(read, preview, cancel, sink),
            Self::Demo(_) | Self::File(_) => self.sqlite_scan(read, preview, cancel, sink),
            #[cfg(feature = "duckdb")]
            Self::DuckDb(path) => duck::scan(self, path, read, preview, cancel, sink),
        };
        cancel.check()?;
        result
    }
}
