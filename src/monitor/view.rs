use super::*;
use gpui_component::{Disableable, scroll::ScrollableElement};

fn elapsed(n: i64) -> String {
    format!("{:02}:{:02}:{:02}", n / 3600, (n / 60) % 60, n % 60)
}

fn option(current: u32, interval: bool, cx: &Context<Workspace>) -> impl IntoElement + use<> {
    let view = cx.weak_entity();
    let label = move |value: u32| {
        if !interval {
            tr::stats_threshold(value)
        } else if value == 0 {
            tr::stats_manual().into()
        } else {
            tr::stats_interval(value)
        }
    };
    Button::new(if interval {
        "stats-clock"
    } else {
        "stats-long"
    })
    .small()
    .ghost()
    .label(label(current))
    .dropdown_caret(true)
    .tooltip(if interval {
        tr::stats_refresh_tip()
    } else {
        tr::stats_threshold_tip()
    })
    .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, _, _| {
        let choices = if interval {
            [0, 5, 10, 30, 60]
        } else {
            [10, 30, 60, 300, 900]
        };
        for value in choices {
            let view = view.clone();
            menu = menu.item(
                PopupMenuItem::new(label(value))
                    .checked(value == current)
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            if let Content::Monitor(d) = &mut v.doc_mut().content {
                                if interval {
                                    d.interval = value;
                                } else {
                                    d.threshold = value;
                                }
                                if interval && value == 0 {
                                    d.pause();
                                    cx.notify();
                                } else {
                                    v.resume_monitor(cx);
                                }
                            }
                        });
                    }),
            );
        }
        menu
    })
}

impl Workspace {
    fn reports_menu(
        &self,
        current: Option<Detail>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let rights = self.catalog.monitoring.clone();
        let busy = self.doc().busy();
        Button::new("stats-reports")
            .small()
            .ghost()
            .disabled(busy)
            .label(tr::stats_reports())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, _, _| {
                menu = menu.scrollable(true).max_h(px(432.));
                for (group, name) in [
                    tr::stats_connections(),
                    tr::stats_workload(),
                    tr::stats_storage(),
                ]
                .into_iter()
                .enumerate()
                {
                    let mut first = true;
                    for &report in stats::REPORTS {
                        if !rights.has(report) || report.group() != group {
                            continue;
                        }
                        if first {
                            menu = menu.label(name);
                            first = false;
                        }
                        let view = view.clone();
                        let next = Some(Detail { report, pid: None });
                        menu = menu.item(
                            PopupMenuItem::new(report.label())
                                .checked(next == current)
                                .on_click(move |_, w, cx| {
                                    let _ = view.update(cx, |v, cx| v.set_report(next, w, cx));
                                }),
                        );
                    }
                }
                menu
            })
    }

    pub(crate) fn monitor_page(&self, d: &Dashboard, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let rights = &self.catalog.monitoring;
        if !rights.available() {
            return col().p_4().child(tr::stats_permissions()).child(
                p.button("stats-check", "refresh", tr::refresh_objects())
                    .on_click(cx.listener(|v, _, _, cx| v.refresh_catalog(cx))),
            );
        }
        let busy = self.doc().busy();
        let refresh = p
            .button("refresh-monitor", "refresh", "")
            .px_1()
            .tooltip(|w, cx| Tooltip::new(format!("{}  F5", tr::refresh_data())).build(w, cx))
            .when(busy || d.pending, |b| b.opacity(0.45))
            .on_click(cx.listener(|v, _, w, cx| v.refresh_monitor(w, cx)));
        if let Some(detail) = d.detail {
            let sql = rights.sql(detail.report, d.threshold, detail.pid);
            let name = detail.pid.map_or_else(
                || detail.report.label().into(),
                |pid| format!("{}  ·  PID {pid}", detail.report.label()),
            );
            let bar = p
                .strip()
                .px_2()
                .gap_1()
                .child(
                    p.button("stats-back", "left", tr::stats_overview())
                        .text_color(p.blue)
                        .tooltip(|w, cx| Tooltip::new(tr::stats_overview_tip()).build(w, cx))
                        .when(busy, |b| b.opacity(0.4))
                        .on_click(cx.listener(|v, _, w, cx| v.set_report(None, w, cx))),
                )
                .child(glyph("right").text_color(p.muted))
                .child(bold(name).min_w_0().flex_1().truncate())
                .child(self.reports_menu(Some(detail), cx))
                .when_some(sql, |bar, sql| {
                    bar.child(
                        p.button("stats-open-sql", "code", "SQL")
                            .tooltip(|w, cx| Tooltip::new(tr::stats_sql()).build(w, cx))
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.add_console(sql.clone(), Some("pg_catalog".to_owned()), w, cx)
                            })),
                    )
                })
                .children(self.stop_control(cx))
                .when(!busy, |bar| bar.child(refresh));
            return col()
                .flex_1()
                .child(bar)
                .child(
                    row()
                        .px_3()
                        .py_1()
                        .flex_none()
                        .text_xs()
                        .text_color(p.muted)
                        .child(
                            div()
                                .text_color(p.blue)
                                .min_w_0()
                                .truncate()
                                .child(self.source.label()),
                        )
                        .child(rights.scope())
                        .child(div().flex_1().truncate().child(tr::stats_report_manual())),
                )
                .child(self.results(cx));
        }
        let mut content = col()
            .id("stats-body")
            .flex_1()
            .overflow_y_scroll()
            .track_scroll(&self.doc().structure_scroll)
            .p_3()
            .gap_3();
        if let Some(e) = &d.error {
            content = content.child(
                col()
                    .flex_none()
                    .text_color(p.bad)
                    .gap_1()
                    .child(if d.snapshot.is_some() {
                        tr::stats_problem()
                    } else {
                        tr::database_load_error()
                    })
                    .child(e.clone()),
            );
        }
        if let Some(snapshot) = &d.snapshot {
            content = content.child(self.summary(d, snapshot, cx));
        } else if d.pending {
            content = content.child(div().text_color(p.muted).child(tr::loading()));
        }
        content = content.child(self.quick_reports(cx));
        col()
            .flex_1()
            .child(
                p.strip()
                    .gap_1()
                    .px_3()
                    .child(logo(self.source.driver(), 18.))
                    .child(bold(self.source.label()).min_w_0().truncate())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .ml_1()
                            .text_color(p.muted)
                            .child(rights.scope()),
                    )
                    .child(div().flex_1())
                    .when(!d.time.is_empty(), |bar| {
                        bar.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(p.muted)
                                .child(tr::stats_updated(&d.time)),
                        )
                    })
                    .child(option(d.interval, true, cx))
                    .child(refresh)
                    .child(self.reports_menu(None, cx)),
            )
            .child(content.vertical_scrollbar(&self.doc().structure_scroll))
    }

    fn summary(&self, d: &Dashboard, snap: &Snapshot, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let access = &self.catalog.monitoring;
        let mut body = col().gap_3().flex_none();
        if let Some(a) = snap.activity {
            let waiting = if access.has(Report::Blockers) {
                Report::Blockers
            } else {
                Report::Waiting
            };
            let metrics = [
                (tr::sessions(), Report::Sessions, a.sessions, p.text),
                (tr::stats_activity(), Report::Active, a.active, p.blue),
                (
                    tr::stats_long(),
                    Report::Long,
                    a.long,
                    if a.long > 0 { p.bad } else { p.text },
                ),
                (
                    tr::stats_idle(),
                    Report::Idle,
                    a.idle,
                    if a.idle > 0 { p.bad } else { p.text },
                ),
                (
                    tr::stats_blocked(),
                    waiting,
                    a.blocked,
                    if a.blocked > 0 { p.bad } else { p.text },
                ),
            ];
            let mut strip = div()
                .flex()
                .w_full()
                .gap_0()
                .bg(p.panel)
                .rounded(px(5.))
                .border_1()
                .border_color(p.line);
            for (i, (title, report, value, color)) in metrics.into_iter().enumerate() {
                strip = strip.child(
                    col()
                        .id(("stats-metric", i))
                        .justify_between()
                        .px_2()
                        .py_2()
                        .gap_1()
                        .flex_1()
                        .when(i > 0, |v| v.border_l_1().border_color(p.line))
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.hover))
                        .tooltip(move |w, cx| {
                            Tooltip::new(format!("{title} · {}", tr::stats_detail())).build(w, cx)
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .w_full()
                                .flex_none()
                                .line_height(px(16.))
                                .whitespace_normal()
                                .child(title),
                        )
                        .child(
                            row()
                                .child(bold(value.to_string()).text_size(px(23.)).text_color(color))
                                .child(div().flex_1())
                                .child(glyph("right").text_color(p.muted)),
                        )
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.set_report(Some(Detail { report, pid: None }), w, cx)
                        })),
                );
            }
            body = body.child(strip);
        }
        body = body.child(
            row()
                .items_start()
                .gap_3()
                .when(snap.activity.is_some(), |drow| {
                    drow.child(charts::chart(d, p, false))
                })
                .when(snap.totals.is_some(), |drow| {
                    drow.child(charts::chart(d, p, true))
                }),
        );
        if let Some(t) = &snap.totals {
            let cache = t
                .hit_ratio()
                .map_or_else(|| "—".into(), |r| format!("{r:.2}%"));
            let since = t
                .reset
                .as_ref()
                .map_or_else(|| tr::stats_counter_hint().to_owned(), tr::stats_since);
            body = body.child(
                row()
                    .id("stats-db")
                    .px_1()
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .tooltip(move |w, cx| Tooltip::new(since.clone()).build(w, cx))
                    .text_xs()
                    .text_color(p.muted)
                    .child(tr::stats_cache())
                    .child(bold(cache).text_color(p.text))
                    .child(div().w(px(10.)))
                    .child(tr::stats_deadlocks())
                    .child(
                        bold(t.deadlocks.to_string()).text_color(if t.deadlocks > 0 {
                            p.bad
                        } else {
                            p.text
                        }),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(p.blue)
                            .child(tr::stats_db()),
                    )
                    .child(glyph("right").text_color(p.blue))
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.set_report(
                            Some(Detail {
                                report: Report::Database,
                                pid: None,
                            }),
                            w,
                            cx,
                        )
                    })),
            );
        }
        if snap.activity.is_some() {
            let mut issues = col()
                .border_1()
                .border_color(p.line)
                .rounded(px(5.))
                .overflow_hidden()
                .child(
                    row()
                        .bg(p.panel)
                        .px_3()
                        .h(px(36.))
                        .child(bold(tr::stats_attention()))
                        .child(div().flex_1())
                        .child(div().text_xs().text_color(p.muted).child(tr::stats_long()))
                        .child(option(d.threshold, false, cx)),
                );
            if snap.issues.is_empty() {
                issues = issues.child(
                    row()
                        .px_3()
                        .py_3()
                        .child(glyph("check").text_color(p.good))
                        .child(div().text_color(p.muted).child(tr::stats_no_issues())),
                );
            } else {
                for issue in &snap.issues {
                    let pid = issue.pid;
                    let role = issue.role.clone();
                    let age = elapsed(issue.age);
                    issues = issues.child(
                        row()
                            .id(("stats-pid", pid as usize))
                            .px_3()
                            .h(px(33.))
                            .cursor_pointer()
                            .hover(move |d| d.bg(p.hover))
                            .border_t_1()
                            .border_color(p.line)
                            .child(
                                div()
                                    .w(px(88.))
                                    .text_color(p.blue)
                                    .child(format!("PID {pid}")),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(role.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.bad)
                                    .child(issue.state.label()),
                            )
                            .child(
                                div()
                                    .w(px(118.))
                                    .truncate()
                                    .text_color(p.muted)
                                    .child(issue.wait.clone().unwrap_or_default()),
                            )
                            .child(div().font_family(code_font()).child(age.clone()))
                            .child(glyph("right"))
                            .tooltip(move |w, cx| {
                                Tooltip::new(format!(
                                    "{} · {} {role} · {} {age}",
                                    tr::stats_issue_hint(),
                                    tr::stats_role(),
                                    tr::stats_duration()
                                ))
                                .build(w, cx)
                            })
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.set_report(
                                    Some(Detail {
                                        report: Report::Sessions,
                                        pid: Some(pid),
                                    }),
                                    w,
                                    cx,
                                )
                            })),
                    );
                }
            }
            body = body.child(issues);
        }
        body
    }

    fn quick_reports(&self, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let mut groups = row().items_start().gap_3().flex_none();
        for (i, title) in [
            tr::stats_connections(),
            tr::stats_workload(),
            tr::stats_storage(),
        ]
        .into_iter()
        .enumerate()
        {
            let mut list = col()
                .flex_1()
                .gap_1()
                .border_t_1()
                .border_color(p.line)
                .pt_2()
                .child(bold(title).pl_1().mb_1().text_color(p.muted).truncate());
            let mut any = false;
            for &report in stats::REPORTS {
                if report.group() != i || !self.catalog.monitoring.has(report) {
                    continue;
                }
                any = true;
                list = list.child(
                    p.button(("report", report as usize), "", "")
                        .px_1()
                        .gap_1()
                        .child(div().flex_1().min_w_0().truncate().child(report.label()))
                        .child(glyph("right").text_color(p.muted))
                        .tooltip(move |w, cx| Tooltip::new(report.label()).build(w, cx))
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.set_report(Some(Detail { report, pid: None }), w, cx)
                        })),
                );
            }
            if any {
                groups = groups.child(list);
            }
        }
        groups
    }
}
