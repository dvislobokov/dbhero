//! Each tab owns one in-flight job. Reordering or closing a tab cannot redirect a reply.
use super::*;
mod journal;
use dbhero_editor::{Draft, Problem, Statement};
use dbhero_engine::Cancel;
pub use journal::Journal;
use std::time::Duration;

pub struct Job {
    record: Option<journal::Entry>,
    start: Instant,
    cancel: Cancel,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.request();
    }
}
impl Document {
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.output.writing() || self.designer().is_some_and(|d| d.applying)
    }
}

#[cfg(all(test, feature = "ui-tests"))]
pub(crate) fn wait_for_console(view: &Entity<Workspace>, cx: &mut gpui::VisualTestContext) {
    // The console runs on an OS thread. GPUI's test executor can park after
    // receiving the reply but before the last preview sender is dropped.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if view.read_with(cx, |v, _| !v.doc().busy()) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "console job did not finish"
        );
        std::thread::yield_now();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Current,
    Script,
    Plan(bool),
}

pub struct Batch {
    pub draft: Draft,
    pub mode: Mode,
    pub schema: Option<String>,
    pub id: usize,
}

impl Workspace {
    pub fn disconnect_console(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.doc().id;
        if self.doc().busy() || self.doc().session_status().is_none() {
            return;
        }
        let reply = w.prompt(
            PromptLevel::Warning,
            tr::console_discard(),
            Some(tr::console_discard_detail()),
            &[tr::cancel(), tr::console_disconnect()],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if matches!(reply.await, Ok(1)) {
                let _ = this.update(cx, |s, cx| {
                    if let Some(console) = s
                        .docs
                        .iter_mut()
                        .find(|d| d.id == id && !d.busy())
                        .and_then(Document::sql_mut)
                    {
                        console.session = Default::default();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn start_job(&mut self, tab: usize, cx: &mut Context<Self>) -> Cancel {
        let start = Instant::now();
        let cancel = Cancel::default();
        let doc = &mut self.docs[tab];
        let id = doc.id;
        doc.job = Some(Job {
            record: None,
            start,
            cancel: cancel.clone(),
        });
        doc.output.error = None;
        doc.output.export_scope = None;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                let active = this.update(cx, |v, cx| {
                    let running = v
                        .docs
                        .iter()
                        .find(|d| d.id == id)
                        .and_then(|d| d.job.as_ref())
                        .is_some_and(|job| job.start == start);
                    if running && v.doc().id == id {
                        cx.notify();
                    }
                    running
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
        cancel
    }
    pub fn stop_job(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = &self.doc().job {
            job.cancel.request();
            cx.notify();
        }
    }
    pub fn stop_control(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let job = self.doc().job.as_ref()?;
        let p = self.palette();
        let label = if job.cancel.requested() {
            tr::stopping()
        } else {
            tr::stop_query()
        };
        Some(
            p.button(
                "stop-query",
                "stop",
                format!("{label}  {:.1} s", job.start.elapsed().as_secs_f32()),
            )
            .text_color(p.bad)
            .on_click(cx.listener(|s, _, _, cx| s.stop_job(cx))),
        )
    }

    pub fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.doc().busy() {
            return;
        }
        if let Some(index) = self.doc().table_index() {
            self.browse_table(
                index,
                self.doc()
                    .output
                    .grid
                    .request
                    .browse
                    .clone()
                    .unwrap_or_default(),
                w,
                cx,
            );
        } else {
            self.request_batch(Mode::Current, w, cx);
        }
    }

    pub fn request_batch(&mut self, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        if self.doc().busy() {
            return;
        }
        self.dismiss_completion(cx);
        let doc = self.doc();
        let Content::Sql(c) = &doc.content else {
            return;
        };
        let mut draft =
            Draft::capture(&c.editor, self.language.native, mode == Mode::Script, w, cx);
        // Only the explicit plan action may rewrite EXPLAIN. Run always
        // preserves the user's options, output format and following SQL.
        if matches!(mode, Mode::Plan(_))
            && self.source.pg()
            && let Some((_, sql)) = explain::prefix(draft.sql())
        {
            draft.range.start = draft.range.end - sql.len();
        }
        let batch = Batch {
            draft,
            mode,
            id: doc.id,
            schema: c.schema.clone(),
        };
        if mode == Mode::Plan(true) {
            let ms = self.source.dialect() == dbhero_editor::Dialect::Ms;
            let answer = w.prompt(
                PromptLevel::Warning,
                if ms {
                    tr::ms_plan_question()
                } else {
                    tr::analyze_question()
                },
                Some(if ms {
                    tr::ms_plan_warning()
                } else {
                    tr::analyze_notice()
                }),
                &[tr::run(), tr::cancel()],
                cx,
            );
            cx.spawn_in(w, async move |this, cx| {
                if matches!(answer.await, Ok(0)) {
                    let _ =
                        cx.update(|w, cx| this.update(cx, |s, cx| s.prepare_batch(batch, w, cx)));
                }
            })
            .detach();
        } else {
            self.prepare_batch(batch, w, cx);
        }
    }

    pub fn batch_current(&self, batch: &Batch, cx: &App) -> bool {
        self.doc().id == batch.id
            && !self.doc().busy()
            && matches!(&self.doc().content,Content::Sql(c) if c.schema==batch.schema && c.editor.read(cx).text()==batch.draft.text.as_ref())
    }

    pub fn dispatch(
        &mut self,
        batch: Batch,
        mut statements: Vec<Statement>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.batch_current(&batch, cx) {
            return;
        }
        let doc = self.doc_mut();
        let c = doc.sql_mut().unwrap();
        let schema_revision = c.schema_revision;
        c.show_history = false;
        c.validation = None;
        c.editor.update(cx, |input, cx| {
            if let Some(set) = input.diagnostics_mut() {
                set.clear();
            }
            input.focus(w, cx);
            cx.notify();
        });
        let prefs = Preferences::current(cx);
        let record = (prefs.history_size > 0)
            .then(|| journal::Entry::new(&batch, &self.catalog.namespace.database));
        for statement in &mut statements {
            statement.request.limit = prefs.page_size;
            statement.request.schema_revision = schema_revision;
        }
        if let Mode::Plan(analyze) = batch.mode {
            if let Some(statement) = statements.into_iter().next() {
                self.start_plan(statement, analyze, cx);
            }
        } else {
            self.execute(self.active, statements, false, w, cx);
        }
        if let Some(job) = self.doc_mut().job.as_mut() {
            job.record = record;
        }
    }

    pub fn page_to(&mut self, offset: usize, limit: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.doc().busy() || self.doc().output.editing() {
            return;
        }
        let mut request = self.doc().output.grid.request.clone();
        if request.expected.is_none() {
            return;
        }
        request.offset = offset;
        request.limit = limit;
        self.execute(self.active, vec![Statement::plain(request)], true, w, cx);
    }

    pub fn execute(
        &mut self,
        tab: usize,
        statements: Vec<Statement>,
        paging: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.docs[tab].busy() || self.docs[tab].output.pending_edits() {
            return;
        }
        if statements.is_empty() {
            self.docs[tab].output.error = Some(Problem::message(tr::enter_sql()));
            cx.notify();
            return;
        }
        if tab == self.active {
            self.dismiss_completion(cx);
        }
        let doc = &mut self.docs[tab];
        doc.output.plan.visible = false;
        doc.output.started = true;
        let id = doc.id;
        let cancel = self.start_job(tab, cx);
        let started = self.docs[tab].job.as_ref().map(|job| job.start);
        let source = self.source.clone();
        let session = match &self.docs[tab].content {
            Content::Sql(c) if !paging => Some(c.session.clone()),
            _ => None,
        };
        let (pages, mut first_pages) = tokio::sync::mpsc::unbounded_channel();
        let task = cx.background_executor().spawn(async move {
            execute_batch(&source, session.as_ref(), statements, &cancel, Some(pages))
        });
        cx.spawn_in(w, async move |this, cx| {
            while let Some((index, grid)) = first_pages.recv().await {
                if first_pages.is_closed() {
                    break;
                }
                let _ = cx.update(|w, cx| {
                    this.update(cx, |v, cx| {
                        if let Some(doc) = v.docs.iter_mut().find(|d| d.id == id)
                            && let Some(job) = &doc.job
                            && Some(job.start) == started
                            && !job.cancel.requested()
                        {
                            doc.output.first_page(index, grid, job.start, w, cx);
                        }
                    })
                });
            }
            let (sets, mut error) = task.await;
            if let Some(problem) = &mut error {
                problem.previous = sets.is_empty();
            }
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| {
                    // A catalog reload can revoke a report and cancel its job
                    // while the same tab is already showing another report.
                    if let Some(doc) = v.docs.iter_mut().find(|d| d.id == id)
                        && doc.job.as_ref().map(|job| job.start) == started
                    {
                        doc.finish_job(
                            sets.first().and_then(dbhero_grid::Set::namespace),
                            error.is_some(),
                        );
                        if sets.is_empty() {
                            doc.output.discard_preview(w, cx);
                        } else {
                            doc.output.publish(sets, paging, w, cx);
                        }
                        if let Some(problem) = &error
                            && let Some(console) = doc.sql_mut()
                        {
                            problem.mark(&console.editor, cx);
                        }
                        doc.output.error = error;
                        cx.notify();
                    }
                })
            });
        })
        .detach();
    }
}

pub(crate) fn execute_batch(
    source: &Source,
    session: Option<&dbhero_engine::console::Session>,
    statements: Vec<Statement>,
    cancel: &Cancel,
    pages: Option<tokio::sync::mpsc::UnboundedSender<(usize, dbhero_engine::Grid)>>,
) -> (Vec<dbhero_grid::Set>, Option<Problem>) {
    let script = statements.len() > 1;
    let manual_plan = session.and_then(|s| s.status()).and_then(|s| s.showplan);
    let mut sets = std::collections::VecDeque::new();
    let mut next = 0;
    let mut statements = statements.into_iter().enumerate();
    while let Some((n, mut statement)) = statements.next() {
        let start = Instant::now();
        let request = std::mem::take(&mut statement.request);
        let result = if let Some(session) = session {
            let preview = pages
                .as_ref()
                .map(|sender| dbhero_engine::console::FirstPages {
                    base: next,
                    sender: sender.clone(),
                });
            session.execute_streaming(source, &request, cancel, preview)
        } else {
            source.page(request, cancel).map(|grid| vec![grid])
        };
        match result {
            Ok(grids) => {
                let base = next;
                for mut grid in grids {
                    grid.result_index += base;
                    next = grid.result_index + 1;
                    dbhero_engine::console::retain_result(
                        &mut sets,
                        dbhero_grid::Set::new(grid, start),
                    );
                }
            }
            Err(error) => {
                let mut problem = statement.problem(error, cancel.requested());
                if script {
                    problem.message = tr::failed_statement(n + 1, &problem.message);
                    if manual_plan.is_none() {
                        restore_showplan(source, session, statements, &mut problem);
                    }
                }
                return (sets.into(), Some(problem));
            }
        }
    }
    (sets.into(), None)
}

// On failure respect an explicit matching OFF in the same script. Only issue
// the fixed directive. Never execute arbitrary trailing SQL after an error.
fn restore_showplan(
    source: &Source,
    session: Option<&dbhero_engine::console::Session>,
    mut remaining: impl Iterator<Item = (usize, Statement)>,
    problem: &mut Problem,
) {
    let Some(session) = session else { return };
    let Some(mode) = session.status().and_then(|s| s.showplan) else {
        return;
    };
    if remaining.any(|(_, stmt)| dbhero_editor::context::showplan_off(&stmt.request.sql, mode))
        && let Err(error) = session.execute(
            source,
            &format!("SET {mode} OFF").into(),
            &Cancel::default(),
        )
    {
        problem
            .message
            .push_str(&format!(" · SET {mode} OFF · {error:#}"));
    }
}
