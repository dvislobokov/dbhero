//! Run history is kept in memory per console. Only keep the template from the
//! editor. Both bound statements and result rows may contain sensitive values.
use super::*;
use gpui_component::tooltip::Tooltip;
use std::collections::VecDeque;

#[cfg(test)]
const MAX_RUNS: usize = 30;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Success,
    Failed,
    Cancelled,
}

pub(super) struct Entry {
    start: String,
    template: String,
    schema: Option<String>,
    scope: String,
    path: String,
    elapsed_ms: u128,
    outcome: Outcome,
}

impl Entry {
    pub(super) fn new(batch: &Batch, database: &str) -> Self {
        let prefix = match batch.mode {
            Mode::Plan(true) => "EXPLAIN ANALYZE ",
            Mode::Plan(false) => "EXPLAIN ",
            _ => "",
        };
        let scope = match &batch.schema {
            Some(schema) => format!("{database} · {schema}"),
            None => database.to_owned(),
        };
        Self {
            start: chrono::Local::now().format("%H:%M:%S").to_string(),
            template: format!("{prefix}{}", batch.draft.sql()),
            schema: batch.schema.clone(),
            scope,
            path: String::new(),
            elapsed_ms: 0,
            outcome: Outcome::Success,
        }
    }

    fn finish(
        &mut self,
        actual: Option<&dbhero_engine::Namespace>,
        failed: bool,
        cancelled: bool,
        elapsed: Duration,
    ) {
        self.outcome = match (failed, cancelled) {
            (false, _) => Outcome::Success,
            (true, true) => Outcome::Cancelled,
            _ => Outcome::Failed,
        };
        self.elapsed_ms = elapsed.as_millis();
        if let Some(ns) = actual {
            self.scope = ns.label();
            self.path = ns.path.join(" → ");
        }
    }

    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [&self.scope, &self.path, &self.template]
                .iter()
                .any(|s| s.to_lowercase().contains(query))
    }
}

#[derive(Default)]
pub struct Journal {
    entries: VecDeque<Entry>,
    limit: usize,
    filter: Option<Entity<InputState>>,
}

impl Journal {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }
    pub fn configure(
        &mut self,
        limit: usize,
        translate: bool,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        self.limit = limit;
        self.entries.truncate(limit);
        if translate && let Some(field) = &self.filter {
            field.update(cx, |v, cx| v.set_placeholder(tr::search_queries(), w, cx));
        }
    }
    fn push(&mut self, entry: Entry) {
        if entry.template.is_empty() || entry.template.len() > MAX_BYTES {
            return;
        }
        self.entries.push_front(entry);
        let mut bytes = 0;
        let keep = self
            .entries
            .iter()
            .take(self.limit)
            .take_while(|entry| {
                bytes += entry.template.len();
                bytes <= MAX_BYTES
            })
            .count();
        self.entries.truncate(keep);
    }
    pub fn focus(&self, w: &mut Window, cx: &mut Context<Workspace>) {
        if let Some(filter) = &self.filter {
            filter.update(cx, |v, cx| v.focus(w, cx));
        }
    }
}

impl Document {
    pub fn finish_job(&mut self, ns: Option<&dbhero_engine::Namespace>, failed: bool) {
        let Some(mut job) = self.job.take() else {
            return;
        };
        if let Some(mut entry) = job.record.take()
            && let Some(console) = self.sql_mut()
        {
            entry.finish(ns, failed, job.cancel.requested(), job.start.elapsed());
            console.history.push(entry);
        }
    }
}

impl Workspace {
    pub fn toggle_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_completion(cx);
        if let Some(c) = self.doc_mut().sql_mut() {
            c.show_history = !c.show_history;
            if c.show_history {
                c.history
                    .filter
                    .get_or_insert_with(|| input(tr::search_queries(), "", w, cx));
                c.history.focus(w, cx);
            } else {
                c.editor.update(cx, |v, cx| v.focus(w, cx));
            }
            cx.notify();
        }
    }

    fn open_history_entry(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.doc_mut().sql_mut() else {
            return;
        };
        let Some(run) = c.history.entries.get(index) else {
            return;
        };
        let sql = run.template.clone();
        let schema = run.schema.clone();
        c.show_history = false;
        self.add_console(sql, schema, w, cx);
    }

    pub fn history_view(&self, console: &documents::Console, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let journal = &console.history;
        let Some(filter) = journal.filter.as_ref() else {
            return div();
        };
        let query = filter.read(cx).value().trim().to_lowercase();
        let mut list = col()
            .flex_1()
            .min_h_0()
            .id(("run-history", self.doc().id))
            .overflow_y_scroll();
        let mut found = false;
        for (index, entry) in journal
            .entries
            .iter()
            .enumerate()
            .filter(|(_, r)| r.matches(&query))
        {
            found = true;
            let (outcome, color) = match entry.outcome {
                Outcome::Success => (tr::query_ok(), p.good),
                Outcome::Cancelled => (tr::query_stopped(), p.muted),
                Outcome::Failed => (tr::query_failed(), p.bad),
            };
            let preview = entry
                .template
                .chars()
                .take(320)
                .collect::<String>()
                .replace(['\n', '\r', '\t'], " ");
            let path = entry.path.clone();
            list = list.child(
                col()
                    .id(("open-run", index))
                    .px_3()
                    .py_1()
                    .flex_none()
                    .cursor_pointer()
                    .border_b_1()
                    .border_color(p.line)
                    .hover(move |d| d.bg(p.hover))
                    .child(
                        row()
                            .gap_2()
                            .text_xs()
                            .text_color(p.muted)
                            .child(entry.start.clone())
                            .child(div().text_color(color).child(outcome))
                            .child(tr::elapsed(entry.elapsed_ms))
                            .child(div().truncate().child(entry.scope.clone()))
                            .child(div().flex_1())
                            .child(glyph("right")),
                    )
                    .child(
                        div()
                            .font_family(dbhero_ui::code_font())
                            .text_size(px(14.))
                            .w_full()
                            .h(px(21.))
                            .line_height(px(21.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(preview),
                    )
                    .tooltip(move |w, cx| {
                        Tooltip::new(if path.is_empty() {
                            tr::history_open().to_owned()
                        } else {
                            format!("{}\n{path}", tr::history_open())
                        })
                        .build(w, cx)
                    })
                    .on_click(cx.listener(move |s, _, w, cx| s.open_history_entry(index, w, cx))),
            );
        }
        let empty = journal.entries.is_empty();
        let title = row()
            .h(px(38.))
            .px_2()
            .flex_none()
            .gap_2()
            .border_b_1()
            .border_color(p.line)
            .child(
                div().w(px(250.)).child(
                    Input::new(filter)
                        .small()
                        .cleanable(true)
                        .prefix(glyph("filter")),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .truncate()
                    .child(tr::history_session()),
            )
            .child(div().flex_1())
            .when(!empty, |r| {
                r.child(
                    p.button("clear-runs", "", tr::clear_runs())
                        .text_color(p.muted)
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(c) = s.doc_mut().sql_mut() {
                                c.history.entries.clear();
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                p.button("close-runs", "close", "")
                    .on_click(cx.listener(|s, _, w, cx| s.toggle_history(w, cx))),
            );
        col()
            .flex_1()
            .min_h_0()
            .child(title)
            .child(list.when(!found, |d| {
                d.child(
                    div()
                        .p_3()
                        .text_color(p.muted)
                        .child(if journal.limit == 0 {
                            tr::history_off()
                        } else if empty {
                            tr::empty_history()
                        } else {
                            tr::history_empty_filter()
                        }),
                )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Batch, Draft, Duration, Entry, Journal, MAX_RUNS, Mode, Outcome, SharedString};
    fn batch(sql: &str, mode: Mode) -> Batch {
        Batch {
            draft: Draft {
                text: SharedString::from(sql.to_owned()),
                range: 0..sql.len(),
                dialect: dbhero_editor::Dialect::Pg,
            },
            mode,
            schema: Some("archive".into()),
            id: 1,
        }
    }

    #[test]
    fn history_uses_original_template_and_actual_scope() {
        let run = batch("SELECT :n, 'пример'", Mode::Plan(true));
        let mut entry = Entry::new(&run, "shop");
        let ns = dbhero_engine::Namespace {
            database: "shop".into(),
            current: Some("archive".into()),
            configured: "archive".into(),
            path: vec!["pg_catalog".into(), "archive".into()],
        };
        entry.finish(Some(&ns), false, false, Duration::from_millis(730));
        assert_eq!(entry.template, "EXPLAIN ANALYZE SELECT :n, 'пример'");
        assert_eq!(entry.schema.as_deref(), Some("archive"));
        assert!(entry.matches("pg_catalog") && entry.matches("пример") && entry.matches("shop"));
        assert_eq!(entry.elapsed_ms, 730);
        assert_eq!(entry.outcome, Outcome::Success);
    }
    #[test]
    fn repeated_launches_remain_distinct_and_bounded() {
        let mut history = Journal::new(MAX_RUNS);
        for n in 0..MAX_RUNS + 2 {
            let mut item = Entry::new(&batch("SELECT 1", Mode::Current), "shop");
            item.finish(
                None,
                true,
                n == MAX_RUNS + 1,
                Duration::from_millis(n as u64),
            );
            history.push(item);
        }
        assert_eq!(history.entries.len(), MAX_RUNS);
        assert_eq!(history.entries[0].outcome, Outcome::Cancelled);
        assert_eq!(history.entries[1].outcome, Outcome::Failed);
        assert_eq!(history.entries.back().unwrap().elapsed_ms, 2);
    }
}
