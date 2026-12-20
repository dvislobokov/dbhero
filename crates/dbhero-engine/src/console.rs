//! A console has a single owner for its physical connection. The first run
//! starts a worker. Closing the tab drops its sender, so driver shutdown and
//! rollback on disconnect never block the render thread.
use super::*;
use std::sync::{Arc, Mutex, mpsc};

mod snapshot;
pub(super) use snapshot::Results;
pub use snapshot::Snapshot;
#[cfg(feature = "duckdb")]
mod duck;
mod sqlite;
#[cfg(test)]
mod tests;

// Limit retained snapshots and temporary files, never execution. This applies
// both within a single driver response and across a script of many requests.
const RESULT_LIMIT: usize = 64;

pub fn retain_result<T>(sets: &mut std::collections::VecDeque<T>, value: T) {
    if sets.len() == RESULT_LIMIT {
        sets.pop_front();
    }
    sets.push_back(value);
}

#[derive(Debug)]
pub struct SessionEnded;
impl std::fmt::Display for SessionEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr::console_disconnected())
    }
}

#[derive(Clone, Debug)]
pub struct Status {
    pub namespace: Namespace,
    pub schema_revision: u64,
    pub transaction: bool,
    pub showplan: Option<&'static str>,
}

impl Status {
    fn new(namespace: Namespace) -> Self {
        Self {
            namespace,
            schema_revision: 0,
            transaction: false,
            showplan: None,
        }
    }
    // This is a conservative UI hint for engines whose driver does not
    // expose transaction state. Never issue a probe between user statements:
    // it changes @@ROWCOUNT, FOUND_ROWS() and similar connection state.
    pub(super) fn observe(&mut self, sql: &str, dialect: dbhero_core::Dialect) {
        use dbhero_core::Dialect::Ms;
        use dbhero_sql::context;
        let tokens = context::tokenize(sql, 0, dialect, true).unwrap_or_default();
        for statement in tokens.split(|t| t.key == ";") {
            let key = |n: usize| statement.get(n).map_or("", |t| t.key.as_str());
            match key(0) {
                "SET" if dialect == Ms && context::showplan_name(key(1)).is_some() => {
                    self.showplan = context::showplan_name(key(1)).filter(|_| key(2) == "ON");
                }
                _ if self.showplan.is_some() => (),
                "BEGIN"
                    if dialect != Ms
                        || matches!(key(1), "TRAN" | "TRANSACTION" | "DISTRIBUTED") =>
                {
                    self.transaction = true
                }
                "START" if key(1) == "TRANSACTION" => self.transaction = true,
                "COMMIT" | "ROLLBACK" | "ABORT" | "END" if key(1) != "TO" && key(2) != "TO" => {
                    self.transaction = statement
                        .windows(2)
                        .any(|p| p[0].key == "AND" && p[1].key == "CHAIN");
                }
                "SET" if dialect.mysql() && key(1) == "AUTOCOMMIT" => {
                    self.transaction = matches!(key(3), "0" | "OFF")
                }
                _ => {}
            }
        }
    }
}

pub enum Plan {
    Postgres(serde_json::Value),
    SqlServer(Vec<String>),
}
enum Response {
    Output(Vec<Grid>),
    Plan(Plan, Namespace),
}
struct Job {
    read: Read,
    analyze: Option<bool>,
    pages: Option<FirstPages>,
    cancel: Cancel,
    reply: mpsc::Sender<Result<Response>>,
}
/// One immutable first page per result, indexed across the entire script.
/// The console worker must never wait for the UI to consume a page.
#[derive(Clone)]
pub struct FirstPages {
    pub base: usize,
    pub sender: tokio::sync::mpsc::UnboundedSender<(usize, Grid)>,
}

#[derive(Clone, Default)]
pub struct Session {
    queue: Arc<Mutex<Option<mpsc::Sender<Job>>>>,
    status: Arc<Mutex<Option<Status>>>,
}

impl Session {
    pub fn status(&self) -> Option<Status> {
        self.status.lock().unwrap().clone()
    }

    fn call(
        &self,
        source: &Source,
        read: &Read,
        analyze: Option<bool>,
        pages: Option<FirstPages>,
        cancel: &Cancel,
    ) -> Result<Response> {
        cancel.check()?;
        ensure!(!read.text().is_empty(), tr::enter_sql());
        ensure!(
            (1..=10_000).contains(&read.limit) && read.browse.is_none() && read.snapshot.is_none(),
            tr::invalid_page()
        );
        let (reply, result) = mpsc::channel();
        let mut queue = self.queue.lock().unwrap();
        if queue.is_none() {
            let (send, receive) = mpsc::channel();
            let status = self.status.clone();
            let source = source.clone();
            std::thread::Builder::new()
                .name("dbhero-console".into())
                .spawn(move || worker(source, receive, status))?;
            *queue = Some(send);
        }
        let job = Job {
            read: read.clone(),
            analyze,
            pages,
            cancel: cancel.clone(),
            reply,
        };
        if queue.as_ref().unwrap().send(job).is_err() {
            *queue = None;
            *self.status.lock().unwrap() = None;
            bail!("{SessionEnded}");
        }
        drop(queue);
        result.recv().context(SessionEnded)?
    }

    pub fn execute(&self, source: &Source, read: &Read, cancel: &Cancel) -> Result<Vec<Grid>> {
        self.execute_streaming(source, read, cancel, None)
    }

    pub fn execute_streaming(
        &self,
        source: &Source,
        read: &Read,
        cancel: &Cancel,
        pages: Option<FirstPages>,
    ) -> Result<Vec<Grid>> {
        let Response::Output(sets) = self.call(source, read, None, pages, cancel)? else {
            unreachable!()
        };
        Ok(sets)
    }
    pub fn plan(
        &self,
        source: &Source,
        read: &Read,
        analyze: bool,
        cancel: &Cancel,
    ) -> Result<(Plan, Namespace)> {
        let Response::Plan(plan, ns) = self.call(source, read, Some(analyze), None, cancel)? else {
            unreachable!()
        };
        Ok((plan, ns))
    }
}

fn worker(source: Source, jobs: mpsc::Receiver<Job>, status: Arc<Mutex<Option<Status>>>) {
    let mut live: Option<Live> = None;
    for job in jobs {
        let result = crate::logging::operation(
            &source,
            if job.analyze.is_some() {
                "console_plan"
            } else {
                "console"
            },
            || {
                job.cancel.check()?;
                if live.is_none() {
                    live = Some(Live::open(&source)?);
                }
                let connection = live.as_mut().unwrap();
                job.cancel.check()?;
                let result = connection.run(&job);
                if connection.closed() {
                    live = None;
                    return match result {
                        Err(error) => Err(error.context(SessionEnded)),
                        Ok(_) => bail!("{SessionEnded}"),
                    };
                }
                result
            },
            |r| match r {
                Response::Output(grids) => grids.iter().map(|g| g.rows.len()).sum(),
                Response::Plan(..) => 1,
            },
        );
        *status.lock().unwrap() = live.as_ref().map(|l| l.status.clone());
        if job.reply.send(result).is_err() {
            break;
        }
    }
}

enum Driver {
    Sqlite(Connection),
    #[cfg(feature = "duckdb")]
    Duck(super::duck::Handle),
    Pg(Box<pg::Console>),
    Server(Box<server::Console>),
    External(Box<dyn drivers::Connection>),
}
struct Live {
    driver: Driver,
    status: Status,
}
impl Live {
    fn open(source: &Source) -> Result<Self> {
        let (driver, ns) = match source {
            Source::File(_) | Source::Demo(_) => {
                let db = sqlite::open(source)?;
                (
                    Driver::Sqlite(db),
                    Namespace::fixed(source.label(), "main".into()),
                )
            }
            #[cfg(feature = "duckdb")]
            Source::DuckDb(path) => (
                Driver::Duck(super::duck::connect(path)?),
                Namespace::fixed(source.label(), "main".into()),
            ),
            Source::Postgres(p) => {
                let (driver, ns) = pg::Console::open(p)?;
                (Driver::Pg(Box::new(driver)), ns)
            }
            Source::Server(p) => {
                let (driver, ns) = server::Console::open(p)?;
                (Driver::Server(Box::new(driver)), ns)
            }
            Source::Driver(p) => {
                let mut driver = p.connect()?;
                let ns = driver.start_session()?;
                (Driver::External(driver), ns)
            }
        };
        Ok(Self {
            driver,
            status: Status::new(ns),
        })
    }

    fn closed(&self) -> bool {
        match &self.driver {
            Driver::Sqlite(_) => false,
            #[cfg(feature = "duckdb")]
            Driver::Duck(_) => false,
            Driver::Pg(pg) => pg.closed(),
            Driver::Server(server) => server.closed(),
            Driver::External(driver) => driver.closed(),
        }
    }

    fn run(&mut self, job: &Job) -> Result<Response> {
        let Job {
            read,
            cancel,
            analyze,
            ..
        } = job;
        let status = &mut self.status;
        if let Some(analyze) = *analyze {
            let plan = match &mut self.driver {
                Driver::Sqlite(_) | Driver::External(_) => {
                    bail!(tr::driver_unavailable())
                }
                #[cfg(feature = "duckdb")]
                Driver::Duck(_) => bail!(tr::driver_unavailable()),
                Driver::Pg(pg) => Plan::Postgres(pg.plan(read, analyze, cancel, status)?),
                Driver::Server(server) => {
                    Plan::SqlServer(server.plan(read, analyze, cancel, status)?)
                }
            };
            return Ok(Response::Plan(plan, status.namespace.clone()));
        }
        let mut out = Results::new(read.limit, status.namespace.clone());
        out.pages = job.pages.clone();
        match &mut self.driver {
            Driver::Sqlite(db) => {
                let result = sqlite::run(db, read, cancel, &mut out);
                status.transaction = !db.is_autocommit();
                result?;
            }
            #[cfg(feature = "duckdb")]
            Driver::Duck(db) => {
                let result = duck::run(db, read, cancel, &mut out);
                // duckdb-rs reports autocommit as always on, so track BEGIN/COMMIT from the SQL.
                if result.is_ok() {
                    status.observe(read.text(), dbhero_core::Dialect::DuckDb);
                }
                result?;
            }
            Driver::Pg(pg) => pg.run(read, cancel, &mut out, status)?,
            Driver::Server(server) => server.run(read, cancel, &mut out, status)?,
            Driver::External(driver) => driver.run(read, cancel, &mut out, status)?,
        }
        Ok(Response::Output(out.finish()?))
    }
}
