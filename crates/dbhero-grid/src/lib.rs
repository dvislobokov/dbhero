//! Result grid rendering, selection, paging, editing and export.
use dbhero_core::i18n as tr;
use dbhero_editor::{Dialect, EditorDoc, Problem, Statement};
use dbhero_engine as db;
use dbhero_engine::Grid;
use dbhero_engine::browse::{Browse, Operator, Predicate};
use dbhero_export::{Format, Progress, Rows};
use dbhero_ui::*;
use gpui::prelude::*;
use gpui::*;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
};
use std::sync::{Arc, atomic::Ordering::Relaxed};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};
gpui::actions!(db_hero, [NextCell, PreviousCell]);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NextCell, Some("DataCell")),
        KeyBinding::new("shift-tab", PreviousCell, Some("DataCell")),
    ]);
}

mod columns;
pub mod editing;
pub mod explain;
mod export_menu;
mod host;
mod inspector;
use columns::{Columns, GUTTER};
mod paging;
pub mod presentation;
use presentation::EnterAction;
mod selection;
mod table;
mod tabs;
pub use columns::ColumnsHost;
pub use editing::{ChoicesHost, DialogHost, EditingHost, InlineHost, JsonEditorHost};
pub use explain::PlanHost;
pub use export_menu::ExportMenuHost;
pub use host::{GridDoc, GridHost, GridPrefs};
pub use inspector::InspectorHost;
pub use paging::PagingHost;
pub use selection::SelectionHost;
pub use table::TableHost;
pub use tabs::TabsHost;

pub fn input<V: 'static>(
    placeholder: &str,
    value: &str,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder.to_owned())
            .default_value(value.to_owned())
    });
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    input
}

#[derive(Clone, Copy)]
pub enum Target {
    Header(usize),
    Cell(usize, usize),
}

// Use the original row index, even when the visible rows are filtered or sorted.
#[cfg(test)]
fn row_tsv(row: &[db::Cell]) -> String {
    tsv(row.iter().map(|c| c.text.as_str()))
}
fn tsv<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let mut text = String::new();
    for (i, cell) in items.enumerate() {
        if i > 0 {
            text.push('\t');
        }
        if cell.contains(['\t', '\n', '\r', '"']) {
            text.push('"');
            text.push_str(&cell.replace('"', "\"\""));
            text.push('"');
        } else {
            text.push_str(cell);
        }
    }
    text
}

fn copy_item(title: &'static str, text: impl Fn() -> String + 'static) -> PopupMenuItem {
    PopupMenuItem::new(title)
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text())))
}

#[cfg(test)]
mod tests {
    use super::{db, row_tsv};

    #[test]
    fn table_caption_is_independent_of_the_session_search_path() {
        let scope = db::Namespace::fixed("shop".into(), "public".into());
        assert_eq!(scope.result_label(Some("reports")), "shop · reports");
        assert_eq!(scope.result_label(Some("shop")), "shop");
        assert_eq!(scope.result_label(None), "shop · public");
        assert_eq!(scope.label(), "shop · public");
    }

    #[test]
    fn clipboard_row_keeps_full_values_and_quotes_embedded_separators() {
        let long = "я".repeat(900);
        let row = [long.as_str(), "a\tb", "c\n\"d\"", ""].map(|s| db::Cell {
            text: s.into(),
            kind: db::Kind::Text,
        });
        assert_eq!(
            row_tsv(&row),
            format!("{long}\t\"a\tb\"\t\"c\n\"\"d\"\"\"\t")
        );
    }
}

#[derive(Default)]
pub struct ExportStatus {
    task: Option<Arc<Progress>>,
    message: String,
    failed: bool,
}
impl Drop for ExportStatus {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.cancelled.store(true, Relaxed);
            task.stop.request();
        }
    }
}
struct VisibleRows {
    filter: String,
    sort: Option<(usize, bool)>,
    indices: Rc<Vec<usize>>,
}

pub struct Set {
    pub pinned: bool,
    ordinal: usize,
    grid: Arc<Grid>,
    layout: Arc<Columns>,
    elapsed_ms: u128,
    timestamp: String,
}
impl Set {
    pub fn namespace(&self) -> Option<&db::Namespace> {
        self.grid.request.expected.as_ref()
    }
    pub fn new(grid: Grid, start: Instant) -> Self {
        Self {
            pinned: false,
            ordinal: 0,
            layout: Arc::new(Columns::new(&grid)),
            grid: Arc::new(grid),
            elapsed_ms: start.elapsed().as_millis(),
            timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
        }
    }
}
pub struct Output {
    pub edits: editing::State,
    pub plan: explain::Panel,
    pub filter: Entity<InputState>,
    pub grid: Arc<Grid>,
    scroll: ScrollHandle,
    resize_start: Option<(usize, f32, f32)>,
    rows_scroll: UniformListScrollHandle,
    layout: Arc<Columns>,
    visible_rows: RefCell<Option<VisibleRows>>,
    pub started: bool,
    pending: Option<Browse>,
    predicate: Option<table::Filter>,
    pub sets: Vec<Set>,
    omitted_results: usize,
    tabs_scroll: ScrollHandle,
    active_set: usize,
    preview_sets: Option<tabs::Preview>,
    pub export_scope: Option<export_menu::Scope>,
    export_bounds: Rc<Cell<Bounds<Pixels>>>,
    all: bool,
    pub error: Option<Problem>,
    copied: bool,
    sort: Option<(usize, bool)>,
    pub selected: Option<(usize, usize)>,
    anchor: Option<(usize, usize)>,
    pub grid_focus: FocusHandle,
    inspect: bool,
    cell_view: bool,
    pretty: bool,
    preview: RefCell<Option<inspector::Preview>>,
}
impl Output {
    pub fn waiting_for_table(&self) -> bool {
        self.pending.is_some()
    }

    pub fn reload_after_ddl<V: GridHost>(&mut self, w: &mut Window, cx: &mut Context<V>) {
        // A previous page, filter or sort can reference a removed column.
        // Resolve the new primary key before fetching the first page.
        *self = Self::new(w, cx);
        self.started = true;
        self.pending = Some(Browse::default());
    }

    pub fn new<V: GridHost>(w: &mut Window, cx: &mut Context<V>) -> Self {
        Self::empty(input(tr::loaded_rows_only(), "", w, cx), cx.focus_handle())
    }

    pub fn clear_report(&mut self) {
        *self = Self::empty(self.filter.clone(), self.grid_focus.clone());
    }

    fn empty(filter: Entity<InputState>, grid_focus: FocusHandle) -> Self {
        Self {
            edits: Default::default(),
            plan: Default::default(),
            filter,
            grid: Arc::default(),
            scroll: ScrollHandle::new(),
            resize_start: None,
            rows_scroll: UniformListScrollHandle::new(),
            layout: Arc::default(),
            visible_rows: RefCell::default(),
            started: false,
            pending: None,
            predicate: None,
            sets: vec![],
            omitted_results: 0,
            tabs_scroll: ScrollHandle::new(),
            active_set: 0,
            preview_sets: None,
            export_scope: None,
            export_bounds: Default::default(),
            all: false,
            error: None,
            copied: false,
            sort: None,
            selected: None,
            anchor: None,
            grid_focus,
            inspect: false,
            cell_view: false,
            pretty: true,
            preview: RefCell::default(),
        }
    }
    pub fn configure_grid(&mut self, prefs: presentation::GridOptions) {
        for set in &mut self.sets {
            Arc::make_mut(&mut set.layout).configure(prefs);
        }
        if let Some(set) = self.sets.get(self.active_set) {
            self.layout = set.layout.clone();
        }
        self.resize_start = None;
    }
    pub fn publish<V: GridHost>(
        &mut self,
        mut sets: Vec<Set>,
        paging: bool,
        w: &mut Window,
        cx: &mut Context<V>,
    ) {
        let prefs = V::prefs(cx).grid;
        for set in &mut sets {
            Arc::make_mut(&mut set.layout).configure(prefs);
        }
        if let Some(first) = sets.first_mut()
            && (paging || first.grid.request.browse.is_some())
            && self.grid.columns == first.grid.columns
        {
            first.layout = self.layout.clone();
        }
        if paging && !self.sets.is_empty() {
            let current = &mut self.sets[self.active_set];
            let mut page = sets.remove(0);
            page.pinned = current.pinned;
            page.ordinal = current.ordinal;
            if current.grid.request.snapshot.is_some() {
                page.timestamp.clone_from(&current.timestamp);
                page.elapsed_ms = current.elapsed_ms;
            }
            *current = page;
        } else {
            self.omitted_results = sets.first().map_or(0, |set| set.grid.result_index);
            let (index, same_page) = tabs::replace(
                &mut self.sets,
                sets,
                self.active_set,
                self.preview_sets.take(),
            );
            self.active_set = index;
            if same_page {
                // The row Arcs haven't changed. Keep scroll, selection, filter and widths.
                self.grid = self.sets[index].grid.clone();
                self.layout = self.sets[index].layout.clone();
                self.tabs_scroll.scroll_to_item(index);
                cx.notify();
                return;
            }
        }
        self.started = true;
        self.show_set(self.active_set, w, cx);
    }
    fn show_set<V: GridHost>(&mut self, index: usize, w: &mut Window, cx: &mut Context<V>) {
        let Some(set) = self.sets.get(index) else {
            return;
        };
        self.active_set = index;
        if let Some(position) = self.visible_sets().position(|(i, _)| i == index) {
            self.tabs_scroll.scroll_to_item(position);
        }
        self.grid = set.grid.clone();
        self.edits = Default::default();
        let grid = &self.grid;
        self.filter.update(cx, |v, cx| v.set_value("", w, cx));
        self.visible_rows.take();
        self.scroll = ScrollHandle::new();
        self.resize_start = None;
        self.rows_scroll = UniformListScrollHandle::new();
        self.export_scope = None;
        self.all = false;
        self.copied = false;
        self.predicate = None;
        self.sort = grid
            .request
            .browse
            .as_ref()
            .and_then(|b| b.order.as_ref())
            .and_then(|(name, desc)| {
                grid.columns
                    .iter()
                    .position(|c| c == name)
                    .map(|i| (i, *desc))
            });
        self.selected = None;
        self.anchor = None;
        self.inspect = false;
        self.preview.take();
        self.layout = set.layout.clone();
        cx.notify();
    }
    fn indices(&self, cx: &App) -> Rc<Vec<usize>> {
        let filter = self.filter.read(cx).value().to_lowercase();
        // Editing SQL and navigating completions should not rescan or sort the result.
        if let Some(rows) = self.visible_rows.borrow().as_ref()
            && rows.sort == self.sort
            && rows.filter == filter
        {
            return rows.indices.clone();
        }
        let mut ids: Vec<_> = (0..self.grid.rows.len())
            .filter(|&i| {
                filter.is_empty()
                    || self
                        .layout
                        .order
                        .iter()
                        .any(|&j| self.grid.rows[i][j].to_lowercase().contains(&filter))
            })
            .collect();
        if self.grid.request.browse.is_none()
            && let Some((j, reverse)) = self.sort
        {
            let number = ids
                .iter()
                .all(|i| self.grid.rows[*i][j].parse::<f64>().is_ok());
            ids.sort_by(|&a, &b| {
                let (a, b) = (&self.grid.rows[a][j], &self.grid.rows[b][j]);
                let order = if number {
                    a.parse::<f64>().unwrap().total_cmp(&b.parse().unwrap())
                } else {
                    a.cmp(b)
                };
                if reverse { order.reverse() } else { order }
            })
        }
        let indices = Rc::new(ids);
        self.visible_rows.replace(Some(VisibleRows {
            filter,
            sort: self.sort,
            indices: indices.clone(),
        }));
        indices
    }
}
pub trait ResultsHost: GridHost {
    fn result_menu(
        &self,
        target: Rc<Cell<Option<Target>>>,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<Self> {
        let view = cx.weak_entity();
        let id = self.doc().id();
        let out = &self.doc().output();
        let grid = out.grid.clone();
        let sort = out.sort;
        let pending = out.pending_edits();
        let layout = out.layout.clone();
        move |mut menu, _, cx| {
            let Some(target) = target.take() else {
                return menu;
            };
            let j = match target {
                Target::Header(j) => j,
                Target::Cell(i, j) => {
                    let value = grid.clone();
                    let row = grid.clone();
                    let layout = layout.clone();
                    menu = menu
                        .item(copy_item(tr::copy_value(), move || {
                            value.rows[i][j].text.clone()
                        }))
                        .item(copy_item(tr::copy_row(), move || {
                            tsv(layout.order.iter().map(|&j| row.rows[i][j].text.as_str()))
                        }));
                    j
                }
            };
            if let Some(owner) = view.upgrade()
                && owner.read(cx).doc().id() == id
                && Arc::ptr_eq(&owner.read(cx).doc().output().grid, &grid)
            {
                if let Target::Cell(i, j) = target {
                    if owner.read(cx).json_available(i, j) {
                        let view = view.clone();
                        let original = grid.clone();
                        menu = menu.item(PopupMenuItem::new(tr::json_open()).on_click(
                            move |_, w, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    if v.doc().id() == id
                                        && Arc::ptr_eq(&v.doc().output().grid, &original)
                                    {
                                        v.open_json(i, j, w, cx);
                                    }
                                });
                            },
                        ));
                    }
                    for (label, headers) in [(tr::copy_area(), false), (tr::copy_headings(), true)]
                    {
                        let v = view.clone();
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let _ = v.update(cx, |v, cx| {
                                if v.doc().id() == id {
                                    v.copy_area(headers, cx);
                                }
                            });
                        }));
                    }
                }
                menu = owner.read(cx).table_menu(menu, target, view.clone(), cx);
                if matches!(target, Target::Header(_)) {
                    menu = owner.read(cx).column_menu(menu, j, view.clone());
                }
            }
            let name = grid.columns[j].clone();
            let order = |title: &'static str, next: Option<(usize, bool)>| {
                let view = view.clone();
                let grid = grid.clone();
                PopupMenuItem::new(title)
                    .checked(next.is_some() && sort == next)
                    .on_click(move |_, w, cx| {
                        let _ = view.update(cx, |s, cx| {
                            let doc = s.doc();
                            if doc.id() == id && Arc::ptr_eq(&doc.output().grid, &grid) {
                                s.set_order(next, w, cx);
                            }
                        });
                    })
            };
            let menu = menu.item(copy_item(tr::copy_column(), move || name.clone()));
            if pending {
                return menu;
            }
            menu.separator()
                .item(order(tr::ascending(), Some((j, false))))
                .item(order(tr::descending(), Some((j, true))))
                .item(order(tr::reset_sort(), None).disabled(sort.is_none()))
        }
    }

    fn results(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let out = &self.doc().output();
        let data = self.doc().table_index().is_some();
        let prefs = Self::prefs(cx).grid;
        let mut bar = p.strip().gap_1().px_2();
        if out.plan.available() {
            for (show_plan, id, icon, title) in [
                (false, "show-result", "grid", tr::result()),
                (true, "show-plan", "schema", tr::plan()),
            ] {
                bar = bar.child(
                    p.button(id, icon, title)
                        .debug_selector(move || id.to_string())
                        .when(out.plan.visible == show_plan, |tab| {
                            tab.bg(p.selected).text_color(p.blue)
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.doc_mut().output_mut().plan.visible = show_plan;
                            cx.notify();
                        })),
                );
            }
            if out.plan.visible {
                return self.plan_panel(bar, cx);
            }
        } else {
            bar =
                bar.child(glyph("grid"))
                    .child(bold(if data { tr::data() } else { tr::result() }));
        }
        let grid = &out.grid;
        let ids = out.indices(cx);
        let multiple = out.visible_sets().nth(1).is_some();
        let tools = bar.when(!grid.columns.is_empty(), |bar| {
            bar.child(
                div()
                    .text_color(p.muted)
                    .child(if ids.len() != grid.rows.len() {
                        format!("{} / {}", ids.len(), grid.rows.len())
                    } else {
                        ids.len().to_string()
                    }),
            )
            .child(
                div()
                    .text_color(if out.error.is_some() { p.bad } else { p.good })
                    .child(if out.copied {
                        tr::copied().to_owned()
                    } else {
                        out.sets
                            .get(out.active_set)
                            .map(|set| tr::elapsed(set.elapsed_ms))
                            .unwrap_or_default()
                    }),
            )
            .child(div().flex_1())
            .child(
                div().min_w(px(100.)).w(px(185.)).child(
                    Input::new(&out.filter)
                        .prefix(glyph("filter"))
                        .small()
                        .cleanable(true),
                ),
            )
            .child(
                p.button("copy", "copy", tr::copy())
                    .on_click(cx.listener(move |s, _, _, cx| s.copy_area(false, cx))),
            )
            .child(
                p.button("record", "panel", tr::record())
                    .when(out.inspect, |d| d.bg(p.selected))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let out = &mut s.doc_mut().output_mut();
                        out.inspect = !out.inspect;
                        out.cell_view = false;
                        cx.notify()
                    })),
            )
            .when(
                self.doc().is_sql() && !multiple && !out.sets.is_empty(),
                |bar| bar.child(self.pin_result_button(out.active_set, cx)),
            )
            .child(self.export_button(cx))
        });
        let mut page = col()
            .size_full()
            .child(tools)
            .children(self.table_filters(cx));
        if multiple {
            page = page.child(self.result_tabs(cx));
        }
        let mut bottom_bar = None;
        if let Some(set) = out.sets.get(out.active_set) {
            let table_schema = self
                .doc()
                .table_index()
                .and_then(|i| self.tables().get(i))
                .map(|t| t.schema.as_str());
            let name = set
                .namespace()
                .map(|ns| ns.result_label(table_schema))
                .unwrap_or_default();
            let mut line = row()
                .flex_none()
                .h(px(34.))
                .px_2()
                .gap_2()
                .bg(p.panel)
                .when(prefs.pager_bottom, |d| d.border_t_1())
                .when(!prefs.pager_bottom, |d| d.border_b_1())
                .border_color(p.line)
                .text_color(p.muted)
                .text_xs()
                .child(div().truncate().child(name))
                .child(set.timestamp.clone())
                .when_some(out.edits.notice.clone(), |d, msg| {
                    d.child(div().text_color(p.good).child(msg))
                })
                .child(div().flex_1());
            if let Some(message) = out.input_error() {
                line = line.child(div().text_color(p.bad).truncate().child(message.to_owned()));
            } else if out.edits.inline.is_some() {
                let hint = match prefs.enter {
                    EnterAction::Stay => tr::edit_cell_keys(),
                    EnterAction::NextColumn => tr::grid_move_right(),
                    EnterAction::NextRow => tr::grid_move_down(),
                };
                line = line.child(div().truncate().child(hint));
            } else if !grid.rows.is_empty()
                && self.editable_table(cx)
                && !out.pending_edits()
                && out.edits.notice.is_none()
            {
                line = line.child(div().truncate().child(tr::edit_cell_hint()));
            }
            let bar = if out.previewing(out.active_set) {
                line.child(div().text_color(p.blue).child(tr::loading_more_rows()))
            } else {
                line.child(self.page_controls(cx))
            };
            if prefs.pager_bottom {
                bottom_bar = Some(bar);
            } else {
                page = page.child(bar);
            }
        }
        if let Some(err) = &out.error {
            let msg = err.message.clone();
            page = page.child(
                row()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .bg(p.panel)
                    .when(!grid.columns.is_empty() && err.previous, |r| {
                        r.child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .child(tr::previous_result()),
                        )
                    })
                    .child(
                        div()
                            .id("query-error")
                            .flex_1()
                            .text_color(p.bad)
                            .when(data, |d| d.max_h(px(124.)).overflow_y_scroll())
                            .when(!data, |d| d.cursor_pointer().line_clamp(3))
                            .child(msg.clone())
                            .on_click(cx.listener(|s, _, w, cx| s.doc().jump_error(w, cx))),
                    )
                    .child(
                        p.button("copy-query-error", "copy", "")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(msg.clone()))
                            }),
                    )
                    .child(
                        p.button("close-query-error", "close", "")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.doc_mut().output_mut().error = None;
                                cx.notify();
                            })),
                    ),
            );
            if grid.columns.is_empty() {
                return page;
            }
        }
        if grid.columns.is_empty() {
            let busy = self.doc().busy();
            let mut placeholder = row().flex_1().justify_center().text_color(p.muted);
            if !busy && self.doc().is_sql() {
                let key = if cfg!(target_os = "macos") {
                    "⌘ Enter"
                } else {
                    "Ctrl + Enter"
                };
                placeholder = placeholder.child(
                    p.button("run-empty", "run", tr::run_hint())
                        .h(px(36.))
                        .gap_3()
                        .child(
                            div()
                                .rounded(px(4.))
                                .px_2()
                                .py_0p5()
                                .border_1()
                                .border_color(p.line)
                                .bg(p.panel)
                                .text_xs()
                                .child(key),
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.run(w, cx))),
                );
            } else if busy {
                placeholder = placeholder.child(tr::query_running());
            }
            return page.child(placeholder);
        }
        let width = px(out.layout.width());
        // Keep the sheet fixed. Only unpinned column slots receive the horizontal offset.
        let viewport = out.viewport();
        let scroll = out.set_horizontal(f32::from(-out.scroll.offset().x));
        let slots = out
            .layout
            .slots(scroll, if viewport > 0. { viewport } else { 1800. });
        let height = px(prefs.row_height(self.compact()));
        let cell = move |x: f32, w: f32| {
            div()
                .flex_none()
                .absolute()
                .left(px(x))
                .top_0()
                .w(px(w))
                .h_full()
                .line_height(height)
                .px_3()
                .when(prefs.column_lines, |d| d.border_r_1())
                .border_color(p.line)
                .truncate()
        };
        let line = move || {
            row()
                .flex_none()
                .gap_0()
                .w_full()
                .h(height)
                .when(prefs.row_lines, |d| d.border_b_1())
                .border_color(p.line)
        };
        // One deferred context menu per sheet, rather than a menu state per cell.
        let target = Rc::new(Cell::new(None));
        let mut header = line().border_b_1().bg(p.bar);
        for slot in &slots {
            let j = slot.id;
            let name = &grid.columns[j];
            let arrow = match out.sort {
                Some((k, rev)) if j == k => {
                    if rev {
                        "  ↓"
                    } else {
                        "  ↑"
                    }
                }
                _ => "",
            };
            let hit = target.clone();
            header = header.child(
                cell(slot.x, slot.width)
                    .id(("col", j))
                    .when(slot.pinned, |d| d.occlude().bg(p.bar).text_color(p.blue))
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{name}{arrow}"))
                    .child(self.column_handle(j, cx))
                    .hover(move |d| d.bg(p.hover))
                    .on_mouse_down(MouseButton::Right, move |_, _, _| {
                        hit.set(Some(Target::Header(j)))
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        let next = Some((j, s.doc().output().sort == Some((j, false))));
                        s.set_order(next, w, cx);
                    })),
            )
        }
        header = header.child(
            cell(0., GUTTER)
                .id("grid-header-index")
                .text_size(px(13.))
                .px_2()
                .occlude()
                .bg(p.bar)
                .text_color(p.muted)
                .child("#"),
        );
        let rows = ids.clone();
        let data_grid = grid.clone();
        let selected = out.selected;
        let area = out.area(&ids);
        let menu = self.result_menu(target.clone(), cx);
        let mut list = uniform_list(
            "result-rows",
            rows.len(),
            cx.processor(move |workspace, range: std::ops::Range<usize>, _, cx| {
                let grid = &data_grid;
                range
                    .map(|n| {
                        let i = rows[n];
                        let change = workspace.doc().output().change(i);
                        let state = change.map(|c| c.action);
                        let (mark, color) = match state {
                            Some(db::edit::Action::Delete) => ("−", p.bad),
                            Some(db::edit::Action::Insert) => ("+", p.good),
                            Some(db::edit::Action::Update) => ("•", p.blue),
                            None => ("", p.muted),
                        };
                        let bg = if prefs.striped && n % 2 == 1 {
                            p.panel
                        } else {
                            p.bg
                        };
                        let mut line = line().id(("row", i)).bg(bg).hover(move |d| d.bg(p.hover));
                        for slot in &slots {
                            let j = slot.id;
                            let pos = slot.position;
                            if let Some(choice) = workspace.doc().output().cell_choice(i, j) {
                                line = line.child(
                                    cell(slot.x, slot.width)
                                        .id(("editing-enum", j))
                                        .flex()
                                        .px_0()
                                        .occlude()
                                        .bg(p.bg)
                                        .child(choice),
                                );
                                continue;
                            }
                            if let Some(input) = workspace.doc().output().cell_input(i, j) {
                                let invalid = workspace.doc().output().input_error().is_some();
                                line = line.child(
                                    cell(slot.x, slot.width)
                                        .id(("editing-value", j))
                                        .key_context("DataCell")
                                        .on_action(cx.listener(|s, _: &NextCell, w, cx| {
                                            s.tab_cell(false, w, cx)
                                        }))
                                        .on_action(cx.listener(|s, _: &PreviousCell, w, cx| {
                                            s.tab_cell(true, w, cx)
                                        }))
                                        .capture_action(cx.listener(
                                            |s, _: &gpui_component::input::IndentInline, w, cx| {
                                                s.tab_cell(false, w, cx)
                                            },
                                        ))
                                        .capture_action(cx.listener(
                                            |s, _: &gpui_component::input::OutdentInline, w, cx| {
                                                s.tab_cell(true, w, cx)
                                            },
                                        ))
                                        .capture_action(cx.listener(
                                            |s, _: &gpui_component::input::Enter, w, cx| {
                                                w.prevent_default();
                                                cx.stop_propagation();
                                                s.enter_cell(w, cx);
                                            },
                                        ))
                                        .capture_action(cx.listener(
                                            |s, _: &gpui_component::input::Escape, w, cx| {
                                                w.prevent_default();
                                                cx.stop_propagation();
                                                let out = &mut s.doc_mut().output_mut();
                                                out.edits.inline = None;
                                                w.focus(&out.grid_focus);
                                                cx.notify();
                                            },
                                        ))
                                        .occlude()
                                        .flex()
                                        .items_center()
                                        .px_0()
                                        .bg(p.bg)
                                        .border_1()
                                        .border_color(if invalid { p.bad } else { p.blue })
                                        .on_mouse_down_out(cx.listener(|s, _, w, cx| {
                                            if !s.finish_cell(w, cx) {
                                                w.prevent_default();
                                                cx.stop_propagation();
                                            }
                                        }))
                                        .child(
                                            Input::new(input)
                                                .small()
                                                .appearance(false)
                                                .flex_1()
                                                .min_w_0()
                                                .py_0()
                                                .px_1()
                                                .h(height),
                                        ),
                                );
                                continue;
                            }
                            let value = &grid.rows[i][j];
                            let snippet = prefs.display(value, grid.temporal(j));
                            let hit = target.clone();
                            line = line.child(
                                cell(slot.x, slot.width)
                                    .id(SharedString::from(format!("cell:{i}:{j}")))
                                    .debug_selector(move || format!("result-cell-{i}-{j}"))
                                    .when(slot.pinned, |d| d.occlude().bg(bg))
                                    .cursor_pointer()
                                    .when(area.is_some_and(|a| a.contains(n, pos)), |d| {
                                        d.bg(p.selected)
                                    })
                                    .when(value.kind == db::Kind::Null || value.is_empty(), |d| {
                                        d.italic().text_color(p.muted)
                                    })
                                    .when(state == Some(db::edit::Action::Delete), |d| {
                                        d.text_color(p.bad).line_through()
                                    })
                                    .when(
                                        state == Some(db::edit::Action::Insert)
                                            || change.is_some_and(|c| c.values.contains_key(&j)),
                                        |d| d.text_color(color).border_b_1().border_color(color),
                                    )
                                    .when(selected == Some((i, j)), |d| {
                                        d.border_1().border_color(p.blue)
                                    })
                                    .when(value.kind == db::Kind::Number, |d| {
                                        d.text_right().font_family(dbhero_ui::code_font())
                                    })
                                    .child(snippet)
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |s, _, w, cx| {
                                            hit.set(Some(Target::Cell(i, j)));
                                            let out = &mut s.doc_mut().output_mut();
                                            if !area.is_some_and(|a| a.contains(n, pos)) {
                                                out.select((i, j), false, w);
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                            let out = &mut s.doc_mut().output_mut();
                                            out.select((i, j), e.modifiers.shift, w);
                                            if e.click_count == 2 {
                                                w.prevent_default();
                                                s.edit_cell(w, cx);
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .on_mouse_move(cx.listener(
                                        move |s, e: &MouseMoveEvent, w, cx| {
                                            if e.dragging() && !cx.has_active_drag() {
                                                let out = &mut s.doc_mut().output_mut();
                                                if out.grid_focus.is_focused(w)
                                                    && out.selected != Some((i, j))
                                                {
                                                    out.select((i, j), true, w);
                                                    cx.notify();
                                                }
                                            }
                                        },
                                    )),
                            )
                        }
                        line.child(
                            cell(0., GUTTER)
                                .id(("grid-row-index", i))
                                .text_size(px(13.))
                                .px_2()
                                .occlude()
                                .bg(bg)
                                .text_color(color)
                                .child(format!("{mark}{}", grid.request.offset + n + 1)),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(out.rows_scroll.clone())
        .flex_1()
        .min_h_0()
        .w_full();
        list.style().restrict_scroll_to_axis = Some(true);
        let sheet = col()
            .flex_1()
            .id(if data { "data-sheet" } else { "sql-sheet" })
            .track_focus(&out.grid_focus)
            .text_size(px(prefs.font_size.into()))
            .when(prefs.monospace, |d| d.font_family(dbhero_ui::code_font()))
            .overflow_hidden()
            .on_drag_move(cx.listener(Self::drag_column))
            .on_scroll_wheel(cx.listener(|s, e: &ScrollWheelEvent, w, cx| {
                if !s.finish_cell(w, cx) {
                    cx.stop_propagation();
                    return;
                }
                let delta = e.delta.pixel_delta(w.line_height());
                let dx = if e.modifiers.shift && delta.x == px(0.) {
                    delta.y
                } else {
                    delta.x
                };
                if dx != px(0.) {
                    let out = &s.doc().output();
                    out.set_horizontal(f32::from(-out.scroll.offset().x - dx));
                    cx.notify();
                }
            }))
            .child(header)
            .child(list);
        let body = div()
            .flex()
            .min_h_0()
            .flex_1()
            .child(
                col()
                    .flex_1()
                    .h_full()
                    .relative()
                    .child(sheet.context_menu(menu))
                    .child(
                        gpui_component::scroll::Scrollbar::horizontal(&out.scroll)
                            .scrollbar_show(gpui_component::scroll::ScrollbarShow::Always)
                            .scroll_size(size(width, px(0.))),
                    )
                    .child(gpui_component::scroll::Scrollbar::vertical(
                        &out.rows_scroll,
                    )),
            )
            .children(
                self.inspector(&ids, cx)
                    .map(|view| motion::reveal("record-inspector", view, cx)),
            );
        page.child(body).children(bottom_bar)
    }
}
impl<V: GridHost> ResultsHost for V {}

pub trait ExportHost: GridHost {
    fn export_status(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let bar = row().flex_1().min_w_0().justify_end();
        if let Some(task) = &self.export().task {
            let count = task.written.load(Relaxed);
            let task = task.clone();
            bar.child(tr::export_progress(count)).child(
                p.button(
                    "cancel-export",
                    "close",
                    if task.cancelled.load(Relaxed) {
                        tr::cancelling()
                    } else {
                        tr::cancel_export()
                    },
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    task.cancelled.store(true, Relaxed);
                    task.stop.request();
                    cx.notify()
                })),
            )
        } else {
            bar.child(
                div()
                    .truncate()
                    .text_color(if self.export().failed { p.bad } else { p.good })
                    .child(self.export().message.clone()),
            )
        }
    }

    fn start_export(&mut self, data: bool, format: Format, cx: &mut Context<Self>) {
        if self.export().task.is_some() || self.doc().busy() {
            return;
        }
        let out = &self.doc().output();
        let rows = if out.all {
            Rows::all(self.source().clone(), out.grid.request.clone())
        } else {
            Rows::Visible(
                out.grid.clone(),
                out.indices(cx).as_ref().clone(),
                out.layout.order.clone(),
            )
        };
        let name = if data {
            self.doc()
                .table_index()
                .map(|i| self.tables()[i].name.as_str())
                .unwrap_or("table")
        } else {
            "result"
        };
        let name = name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        let file = format!("{name}.{}", format.extension());
        let picker = cx.prompt_for_new_path(std::path::Path::new(""), Some(&file));
        let progress = Arc::new(Progress::default());
        self.export_mut().task = Some(progress.clone());
        self.export_mut().message.clear();
        cx.notify();
        let watch = progress.clone();
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(std::time::Duration::from_millis(300)).await;
                let active = this.update(cx, |s, cx| {
                    if s.export()
                        .task
                        .as_ref()
                        .is_some_and(|p| Arc::ptr_eq(p, &watch))
                    {
                        cx.notify();
                        true
                    } else {
                        false
                    }
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        let source = self.source().clone();
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) => {
                    let task = progress.clone();
                    cx.background_executor()
                        .spawn(async move {
                            dbhero_engine::logging::operation(
                                &source,
                                "export",
                                || dbhero_export::save(&path, format, rows, &task),
                                |n| *n,
                            )
                        })
                        .await
                        .map(Some)
                }
                Ok(Err(err)) => Err(err),
                _ => Ok(None),
            };
            let _ = this.update(cx, |s, cx| {
                s.export_mut().task = None;
                s.export_mut().failed = false;
                s.export_mut().message = match result {
                    Ok(Some(count)) => tr::export_saved(format.extension().to_uppercase(), count),
                    Ok(None) => String::new(),
                    Err(_) if progress.cancelled.load(Relaxed) => tr::export_cancelled().into(),
                    Err(err) => {
                        s.export_mut().failed = true;
                        tr::export_error(err)
                    }
                };
                cx.notify()
            });
        })
        .detach();
    }
}
impl<V: GridHost> ExportHost for V {}
