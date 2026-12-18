use super::*;
use gpui_component::tooltip::Tooltip;

#[derive(Clone, Copy)]
pub(super) struct Preview {
    // Keep the previous results alive until the new command succeeds.
    first: usize,
    previous: usize,
}

impl Output {
    pub(super) fn visible_sets(&self) -> impl Iterator<Item = (usize, &Set)> {
        self.sets
            .iter()
            .enumerate()
            .filter(|(i, set)| self.preview_sets.is_none() || set.pinned || self.previewing(*i))
    }

    pub(super) fn previewing(&self, index: usize) -> bool {
        self.preview_sets.is_some_and(|p| index >= p.first)
    }

    pub(crate) fn first_page(
        &mut self,
        ordinal: usize,
        grid: Grid,
        start: Instant,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let first = self.preview_sets.is_none();
        if first {
            self.preview_sets = Some(Preview {
                first: self.sets.len(),
                previous: self.active_set,
            });
        }
        let mut set = Set::new(grid, start);
        set.ordinal = ordinal;
        Arc::make_mut(&mut set.layout).configure(Preferences::current(cx).grid);
        self.sets.push(set);
        if first {
            self.show_set(self.sets.len() - 1, w, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn discard_preview(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        if let Some(preview) = self.preview_sets.take() {
            self.sets.truncate(preview.first);
            if self.sets.is_empty() {
                self.grid = Arc::default();
                self.layout = Arc::default();
                self.visible_rows.take();
                self.selected = None;
                self.anchor = None;
                self.inspect = false;
                self.preview.take();
                self.sort = None;
            } else {
                self.show_set(preview.previous, w, cx);
            }
        }
    }
}

/// Keep pinned snapshots across successful runs. Match each provisional page
/// to the same statement/result number, even if a later statement failed.
pub(super) fn replace(
    old: &mut Vec<Set>,
    mut incoming: Vec<Set>,
    active: usize,
    preview: Option<Preview>,
) -> (usize, bool) {
    let first = incoming.first().map_or(0, |set| set.grid.result_index);
    for (i, set) in incoming.iter_mut().enumerate() {
        set.ordinal = first + i;
    }
    let mut focus = None;
    if let Some(p) = preview {
        if active < p.first && old[active].pinned {
            focus = Some(old[..active].iter().filter(|s| s.pinned).count());
        }
        let pins = old[..p.first].iter().filter(|s| s.pinned).count();
        for (i, provisional) in old.drain(p.first..).enumerate() {
            if let Some(index) = provisional.ordinal.checked_sub(first)
                && let Some(final_set) = incoming.get_mut(index)
                && final_set
                    .grid
                    .rows
                    .first()
                    .zip(provisional.grid.rows.first())
                    .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
            {
                final_set.layout = provisional.layout;
                if active == p.first + i {
                    focus = Some(pins + index);
                }
            }
        }
    }
    old.retain(|s| s.pinned);
    // When earlier tabs rolled off, show the script's final result. A user
    // who explicitly selected a retained preview or pin keeps that selection.
    let next = focus.unwrap_or_else(|| old.len() + if first == 0 { 0 } else { incoming.len() - 1 });
    old.append(&mut incoming);
    (next, focus.is_some())
}

impl Workspace {
    pub(super) fn pin_result_button(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let doc = self.doc();
        let set = &doc.output.sets[index];
        let pinned = set.pinned;
        let enabled = !doc.busy() && set.grid.request.snapshot.is_some();
        let p = self.palette();
        let grid = Arc::downgrade(&set.grid);
        p.button(("pin-result", index), "", "")
            .debug_selector(|| format!("pin-result-{index}"))
            .px_1()
            .child(glyph("pin").text_color(if pinned { p.blue } else { p.muted }))
            .when(pinned, |d| d.bg(p.selected))
            .tooltip(move |w, cx| {
                Tooltip::new(if pinned {
                    tr::unpin_result()
                } else {
                    tr::pin_result()
                })
                .build(w, cx)
            })
            .when(!enabled, |d| d.opacity(0.35))
            .when(enabled, |d| {
                d.on_click(cx.listener(move |s, _, _, cx| {
                    let doc = s.doc_mut();
                    if !doc.busy()
                        && let Some(set) = doc.output.sets.get_mut(index)
                        && grid.upgrade().is_some_and(|g| Arc::ptr_eq(&g, &set.grid))
                    {
                        set.pinned = !set.pinned;
                        cx.notify();
                    }
                }))
            })
    }

    pub(super) fn result_tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette();
        let out = &self.doc().output;
        let tabs = row()
            .id("batch-results")
            .overflow_x_scroll()
            .track_scroll(&out.tabs_scroll)
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_1()
            .children(out.visible_sets().map(|(i, set)| {
                let label = if set.pinned {
                    format!("{} · {}", set.ordinal + 1, set.timestamp)
                } else {
                    format!("{} · {}", set.ordinal + 1, set.grid.rows.len())
                };
                let original = Arc::downgrade(&set.grid);
                row()
                    .flex_none()
                    .child(
                        p.button(("set", i), "grid", label)
                            .debug_selector(|| format!("result-{i}"))
                            .when(i == out.active_set, |d| d.bg(p.selected).text_color(p.blue))
                            .on_click(cx.listener(move |v, _, w, cx| {
                                let doc = v.doc();
                                if (!doc.busy() || doc.output.preview_sets.is_some())
                                    && let Some(set) = doc.output.sets.get(i)
                                    && original
                                        .upgrade()
                                        .is_some_and(|g| Arc::ptr_eq(&g, &set.grid))
                                {
                                    v.doc_mut().output.show_set(i, w, cx);
                                }
                            })),
                    )
                    .when(self.doc().is_sql(), |d| {
                        d.child(self.pin_result_button(i, cx))
                    })
            }));
        row()
            .flex_none()
            .h(px(32.))
            .px_2()
            .bg(p.panel)
            .when(
                out.preview_sets.is_none() && out.omitted_results > 0,
                |bar| {
                    bar.child(
                        div()
                            .flex_none()
                            .pr_2()
                            .text_color(p.muted)
                            .child(tr::results_from(out.omitted_results + 1)),
                    )
                },
            )
            .child(tabs)
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Grid, Instant, Preview, Set, db, replace};
    fn set(n: &str) -> Set {
        let mut grid = Grid::default();
        grid.columns = vec!["x".into()];
        grid.rows
            .push(Arc::new(vec![db::Cell::new(n, db::Kind::Text)]));
        Set::new(grid, Instant::now())
    }

    #[test]
    fn only_pins_survive_and_unpinning_releases_the_snapshot() {
        let mut tabs = vec![set("old"), set("pin")];
        tabs[1].pinned = true;
        let reference = Arc::downgrade(&tabs[1].grid);
        assert_eq!(replace(&mut tabs, vec![set("next")], 1, None), (1, false));
        assert_eq!(tabs.len(), 2);
        assert!(Arc::ptr_eq(&tabs[0].grid, &reference.upgrade().unwrap()));
        assert_eq!(tabs[1].grid.rows[0][0], "next");
        tabs[0].pinned = false;
        assert_eq!(replace(&mut tabs, vec![set("last")], 0, None), (0, false));
        assert!(reference.upgrade().is_none());
    }

    #[test]
    fn large_second_result_keeps_focus_and_column_layout() {
        let mut page = set("page");
        page.ordinal = 1;
        let layout = page.layout.clone();
        let complete = Set::new((*page.grid).clone(), Instant::now());
        let mut tabs = vec![set("old"), set("pin"), page];
        tabs[1].pinned = true;
        let preview = Some(Preview {
            first: 2,
            previous: 0,
        });
        assert_eq!(
            replace(&mut tabs, vec![set("first"), complete], 2, preview),
            (2, true)
        );
        assert!(Arc::ptr_eq(&layout, &tabs[2].layout));
        assert!(tabs[0].pinned);
    }

    #[test]
    fn discarded_results_preserve_script_numbers_and_matching_preview() {
        let mut page = set("page");
        page.ordinal = 11;
        let mut first = set("result 11");
        Arc::make_mut(&mut first.grid).result_index = 10;
        let complete = Set::new((*page.grid).clone(), Instant::now());
        let mut tabs = vec![set("old"), set("dropped"), page];
        let preview = Some(Preview {
            first: 1,
            previous: 0,
        });
        assert_eq!(
            replace(&mut tabs, vec![first, complete], 2, preview),
            (1, true)
        );
        assert_eq!(tabs[0].ordinal, 10);
        assert_eq!(tabs[1].ordinal, 11);
    }

    #[test]
    fn failed_statement_cannot_replace_earlier_results_with_a_partial_page() {
        let mut tabs = vec![set("old"), set("incomplete")];
        tabs[1].ordinal = 1;
        let preview = Some(Preview {
            first: 1,
            previous: 0,
        });
        assert_eq!(replace(&mut tabs, vec![set("ok")], 1, preview), (0, false));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].grid.rows[0][0], "ok");
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests {
    use crate::{Root, Source, Workspace, catalog, db, editor};
    use gpui::{AppContext, Modifiers, TestAppContext, VisualTestContext, px, size};

    fn click(id: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn pin_page_switch_and_unpin_across_executions(cx: &mut TestAppContext) {
        cx.update(crate::init_components);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let source = Source::demo();
            let catalog = catalog::Prepared::new(&source, source.catalog().unwrap());
            let view =
                cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
            workspace = Some(view.clone());
            Root::new(view, w, cx)
        });
        cx.simulate_resize(size(px(1500.), px(900.)));
        cx.run_until_parked();
        let view = workspace.unwrap();
        let execute = |sql: &str, cx: &mut VisualTestContext| {
            cx.update(|w, cx| {
                view.update(cx, |v, cx| {
                    let read = db::Read {
                        limit: 3,
                        ..sql.into()
                    };
                    v.execute(v.active, vec![editor::Statement::plain(read)], false, w, cx);
                })
            });
            crate::run::wait_for_console(&view, cx);
        };
        execute("SELECT id FROM orders ORDER BY id", cx);
        click("pin-result-0", cx);
        assert!(view.read_with(cx, |v, _| v.doc().output.sets[0].pinned));
        execute("SELECT 999", cx);
        view.read_with(cx, |v, _| {
            assert_eq!(v.doc().output.sets.len(), 2);
            assert_eq!(v.doc().output.grid.rows[0][0], "999");
        });
        click("result-0", cx);
        cx.update(|w, cx| view.update(cx, |v, cx| v.page_to(3, 3, w, cx)));
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert!(v.doc().output.sets[0].pinned);
            assert_eq!(v.doc().output.grid.rows[0][0], "4");
        });
        execute("SELECT 123", cx);
        click("result-0", cx);
        assert!(view.read_with(cx, |v, _| v.doc().output.grid.rows[0][0] == "4"));
        click("pin-result-0", cx);
        execute("SELECT 456", cx);
        view.read_with(cx, |v, _| {
            assert_eq!(v.doc().output.sets.len(), 1);
            assert_eq!(v.doc().output.grid.rows[0][0], "456");
        });
    }
}
