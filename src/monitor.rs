//! A monitoring tab owns its timer. The overview samples small counters only.
//! Drilling into a report pauses sampling and uses the standard result grid.
use super::*;
use dbhero_engine::stats::{self, Report, Snapshot};
use gpui_component::{
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use std::{collections::VecDeque, time::Duration};

mod charts;
mod view;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Detail {
    report: Report,
    pid: Option<i32>,
}

#[derive(Clone, Copy)]
struct Reading {
    at: Instant,
    activity: Option<(f64, f64)>,
    rates: Option<(f64, f64)>,
}

pub struct Dashboard {
    detail: Option<Detail>,
    visible: bool,
    interval: u32,
    threshold: u32,
    task: Option<Task<()>>,
    pending: bool,
    snapshot: Option<Snapshot>,
    samples: VecDeque<Reading>,
    time: String,
    error: Option<String>,
}
impl Default for Dashboard {
    fn default() -> Self {
        Self {
            detail: None,
            visible: false,
            interval: 10,
            threshold: 60,
            task: None,
            pending: false,
            snapshot: None,
            samples: VecDeque::new(),
            time: String::new(),
            error: None,
        }
    }
}
impl Dashboard {
    fn push(&mut self, snap: Snapshot, at: Instant) {
        let rates = self.samples.back().and_then(|prev| {
            let elapsed = at.saturating_duration_since(prev.at).as_secs_f64();
            let previous = self.snapshot.as_ref()?.totals.as_ref()?;
            snap.totals.as_ref()?.rates(previous, elapsed)
        });
        let activity = snap.activity.map(|a| (a.active as f64, a.blocked as f64));
        if self.samples.len() == 90 {
            self.samples.pop_front();
        }
        self.samples.push_back(Reading {
            at,
            rates,
            activity,
        });
        self.time = chrono::Local::now().format("%H:%M:%S").to_string();
        self.error = None;
        self.snapshot = Some(snap);
    }
    fn pause(&mut self) {
        self.task.take();
        self.pending = false;
    }

    fn reset_access(&mut self) {
        *self = Self {
            interval: self.interval,
            threshold: self.threshold,
            visible: self.visible,
            ..Self::default()
        };
    }
}

impl Workspace {
    pub fn open_monitor(&mut self, report: Option<Report>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.catalog.monitoring.available() {
            return;
        }
        let detail = report.map(|report| Detail { report, pid: None });
        if let Some(i) = self.docs.iter().position(Document::is_monitor) {
            if !self.docs[i].busy()
                && let Content::Monitor(view) = &mut self.docs[i].content
            {
                view.detail = detail;
            }
            self.activate(i, w, cx);
        } else {
            let mut doc = Document::monitor(self.allocate_id(), w, cx);
            if let Content::Monitor(view) = &mut doc.content {
                view.detail = detail;
            }
            self.add_doc(doc, w, cx);
        }
        if detail.is_some() && !self.doc().busy() {
            self.set_report(detail, w, cx);
        }
    }

    pub fn pause_monitor(&mut self) {
        for doc in &mut self.docs {
            if let Content::Monitor(view) = &mut doc.content {
                view.visible = false;
                view.pause()
            }
        }
    }

    pub fn reset_monitor_access(&mut self, cx: &mut Context<Self>) {
        let mut visible = false;
        for doc in &mut self.docs {
            if let Content::Monitor(view) = &mut doc.content {
                visible = view.visible;
                view.reset_access();
                doc.job.take();
                doc.output.clear_report();
            }
        }
        if visible {
            self.resume_monitor(cx);
        }
    }

    pub fn resume_monitor(&mut self, cx: &mut Context<Self>) {
        let allowed = self.catalog.monitoring.available();
        let id = self.doc().id;
        let Content::Monitor(view) = &mut self.doc_mut().content else {
            return;
        };
        view.visible = true;
        if !allowed || view.detail.is_some() {
            return;
        }
        view.pause();
        let threshold = view.threshold;
        let interval = view.interval;
        // Hold only a weak reference inside the task. Releasing the document,
        // selecting another connection or changing interval cancels the loop.
        view.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let Some((source, access, revision)) = this
                    .update(cx, |v, cx| {
                        let access = v.catalog.monitoring.clone();
                        if v.doc().id != id || !access.available() {
                            return None;
                        }
                        let Content::Monitor(d) = &mut v.doc_mut().content else {
                            return None;
                        };
                        if d.detail.is_some() {
                            return None;
                        }
                        d.pending = true;
                        cx.notify();
                        Some((v.source.clone(), access, v.catalog.revision))
                    })
                    .ok()
                    .flatten()
                else {
                    return;
                };
                let result = cx
                    .background_executor()
                    .spawn(async move { access.sample(&source, threshold) })
                    .await;
                let again = this.update(cx, |v, cx| {
                    if v.doc().id != id {
                        return false;
                    }
                    let stale = v.catalog.revision != revision;
                    let Content::Monitor(d) = &mut v.doc_mut().content else {
                        return false;
                    };
                    d.pending = false;
                    if d.detail.is_some() {
                        return false;
                    }
                    if !stale {
                        match result {
                            Ok(value) => d.push(value, Instant::now()),
                            Err(e) => {
                                d.error = Some(format!("{e:#}"));
                                d.interval = 0;
                            }
                        }
                    }
                    cx.notify();
                    d.interval != 0
                });
                if !matches!(again, Ok(true)) || interval == 0 {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(interval.into()))
                    .await;
            }
        }));
        cx.notify();
    }

    pub fn refresh_monitor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Content::Monitor(d) = &self.doc().content else {
            return;
        };
        if let Some(detail) = d.detail {
            self.set_report(Some(detail), w, cx);
        } else if !d.pending {
            self.resume_monitor(cx);
        }
    }

    fn set_report(&mut self, detail: Option<Detail>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.doc().is_monitor() || self.doc().busy() {
            return;
        }
        let Content::Monitor(view) = &mut self.doc_mut().content else {
            return;
        };
        view.pause();
        view.detail = detail;
        let threshold = view.threshold;
        self.doc_mut().output = dbhero_grid::Output::new(w, cx);
        w.focus(&self.doc().output.grid_focus);
        if let Some(detail) = detail {
            if let Some(sql) = self
                .catalog
                .monitoring
                .sql(detail.report, threshold, detail.pid)
            {
                let read = dbhero_engine::Read {
                    sql,
                    limit: Preferences::current(cx).page_size,
                    schema: Some("pg_catalog".to_owned()),
                    ..Default::default()
                };
                self.execute(
                    self.active,
                    vec![dbhero_editor::Statement::plain(read)],
                    false,
                    w,
                    cx,
                );
            } else {
                self.doc_mut().output.error =
                    Some(dbhero_editor::Problem::message(tr::stats_permissions()));
            }
        } else {
            self.resume_monitor(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Dashboard, Duration, Instant, Snapshot, stats};

    #[test]
    fn access_change_drops_report_and_samples_but_keeps_preferences() {
        let mut d = Dashboard {
            detail: Some(super::Detail {
                report: stats::Report::Long,
                pid: Some(12),
            }),
            visible: true,
            threshold: 900,
            interval: 0,
            ..Default::default()
        };
        d.push(Snapshot::default(), Instant::now());
        d.pending = true;
        d.reset_access();
        assert!(d.snapshot.is_none() && d.samples.is_empty() && d.detail.is_none());
        assert!(d.time.is_empty() && !d.pending);
        assert!(d.visible);
        assert_eq!((d.threshold, d.interval), (900, 0));
    }

    #[test]
    fn history_is_bounded_and_rates_reset_on_restart() {
        let mut d = Dashboard::default();
        let start = Instant::now();
        for i in 0..100 {
            let snapshot = Snapshot {
                totals: Some(stats::Totals {
                    commit: i,
                    rollback: 0,
                    ..Default::default()
                }),
                ..Default::default()
            };
            d.push(snapshot, start + Duration::from_secs(i as u64 * 5));
        }
        assert_eq!(d.samples.len(), 90);
        assert_eq!(d.samples.back().unwrap().rates, Some((0.2, 0.)));
        d.push(
            Snapshot {
                totals: Some(Default::default()),
                ..Default::default()
            },
            start + Duration::from_secs(500),
        );
        assert_eq!(d.samples.back().unwrap().rates, None);
    }
}
