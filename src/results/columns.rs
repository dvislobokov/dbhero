//! Grid column positions are distinct from source indices. Keep source indices
//! for server filters and foreign keys, display positions for range selection.
use super::*;
use presentation::GridOptions;

pub const GUTTER: f32 = 60.;
const MIN_WIDTH: f32 = 62.;
const MAX_WIDTH: f32 = 900.;

#[derive(Clone, Default)]
pub(super) struct Columns {
    pub order: Vec<usize>,
    widths: Vec<f32>,
    measures: Vec<Option<Measure>>,
    options: GridOptions,
    pinned: usize,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Slot {
    pub id: usize,
    pub position: usize,
    pub x: f32,
    pub width: f32,
    pub pinned: bool,
}

// Sample once when receiving the result. Reapplying a font or number format
// should be O(columns), even when a tab holds many pages or large cell values.
#[derive(Clone, Copy)]
struct Measure {
    plain: usize,
    grouped: usize,
    temporal: Option<db::Temporal>,
    fit_all: bool,
}
impl Measure {
    fn new(grid: &Grid, id: usize, fit_all: bool) -> Self {
        let mut plain = grid.columns[id].chars().take(112).count() + 4;
        let mut grouped = 0;
        let count = if fit_all { grid.rows.len() } else { 80 };
        for row in grid.rows.iter().take(count) {
            let cell = &row[id];
            let len = cell.chars().take(112).count();
            plain = plain.max(len);
            if cell.kind == db::Kind::Number {
                let unsigned = cell.trim_start_matches(['-', '+']);
                let digits = unsigned
                    .bytes()
                    .take(112)
                    .take_while(u8::is_ascii_digit)
                    .count();
                grouped = grouped.max(len + digits.saturating_sub(1) / 3);
            }
        }
        Self {
            plain,
            grouped,
            temporal: grid.temporal(id),
            fit_all,
        }
    }

    fn width(self, options: GridOptions) -> f32 {
        let mut chars = self.plain;
        if options.grouping != presentation::Grouping::None {
            chars = chars.max(self.grouped);
        }
        if let Some(ty) = self.temporal {
            if options.twelve_hour && ty != db::Temporal::Date {
                chars += 4;
            }
            if ty == db::Temporal::TimestampWithZone
                && options.zone != presentation::TimeZone::Source
            {
                chars += 4;
            }
        }
        let scale = f32::from(options.font_size) / 13.;
        let max = if self.fit_all {
            MAX_WIDTH
        } else {
            (380. * scale).min(MAX_WIDTH)
        };
        (chars as f32 * 8. * scale + 28.).round().clamp(92., max)
    }
}

impl Columns {
    pub fn new(grid: &Grid) -> Self {
        let options = GridOptions::default();
        let order: Vec<_> = (0..grid.columns.len()).collect();
        let (widths, measures) = order
            .iter()
            .map(|&id| {
                let metric = Measure::new(grid, id, false);
                (metric.width(options), Some(metric))
            })
            .unzip();
        Self {
            widths,
            order,
            measures,
            options,
            pinned: 0,
        }
    }

    pub(super) fn configure(&mut self, options: GridOptions) {
        if self.options == options {
            return;
        }
        self.options = options;
        for (width, measure) in self.widths.iter_mut().zip(&self.measures) {
            if let Some(measure) = measure {
                *width = measure.width(options);
            }
        }
    }

    fn resize(&mut self, id: usize, width: f32) {
        self.widths[id] = width.clamp(MIN_WIDTH, MAX_WIDTH);
        // An explicit drag freezes that column; double-click returns it to fit.
        self.measures[id] = None;
    }

    fn fit(&mut self, grid: &Grid, id: usize) {
        let size = Measure::new(grid, id, true);
        self.measures[id] = Some(size);
        self.widths[id] = size.width(self.options);
    }

    pub fn width(&self) -> f32 {
        GUTTER + self.order.iter().map(|&i| self.widths[i]).sum::<f32>()
    }

    fn frozen(&self, viewport: f32) -> (usize, f32) {
        let mut width = GUTTER;
        for (i, &id) in self.order[..self.pinned].iter().enumerate() {
            if width + self.widths[id] > viewport - 100. {
                return (i, width);
            }
            width += self.widths[id];
        }
        (self.pinned, width)
    }

    // Only build cells that can be seen. Frozen columns paint last so scrolling
    // columns never intercept clicks underneath them.
    pub fn slots(&self, scroll: f32, viewport: f32) -> Vec<Slot> {
        let (pinned, left) = self.frozen(viewport);
        let mut slots = vec![];
        let mut x = left;
        for (i, &id) in self.order.iter().enumerate().skip(pinned) {
            if x > scroll + viewport + 160. {
                break;
            }
            let width = self.widths[id];
            if x + width >= scroll + left - 160. {
                slots.push(Slot {
                    id,
                    position: i,
                    x: x - scroll,
                    width,
                    pinned: false,
                });
            }
            x += width;
        }
        let mut x = GUTTER;
        for (i, &id) in self.order.iter().take(pinned).enumerate() {
            let width = self.widths[id];
            slots.push(Slot {
                id,
                position: i,
                x,
                width,
                pinned: true,
            });
            x += width;
        }
        slots
    }

    pub fn reveal(&self, pos: usize, scroll: f32, viewport: f32) -> f32 {
        let (pinned, left) = self.frozen(viewport);
        if pos < pinned {
            return scroll;
        }
        let x = GUTTER
            + self.order[..pos]
                .iter()
                .map(|&i| self.widths[i])
                .sum::<f32>();
        let end = x + self.widths[self.order[pos]];
        if x < scroll + left {
            x - left
        } else if end > scroll + viewport {
            (end - viewport).min(x - left)
        } else {
            scroll
        }
    }

    fn pin(&mut self, id: usize) {
        let Some(pos) = self.order.iter().position(|&i| i == id) else {
            return;
        };
        self.order.remove(pos);
        if pos < self.pinned {
            self.pinned -= 1;
            self.order.push(id);
            self.order[self.pinned..].sort_unstable();
        } else {
            self.order.insert(self.pinned, id);
            self.pinned += 1;
        }
    }

    fn hide(&mut self, id: usize) {
        if self.order.len() <= 1 {
            return;
        }
        if let Some(pos) = self.order.iter().position(|&i| i == id) {
            self.order.remove(pos);
            if pos < self.pinned {
                self.pinned -= 1;
            }
        }
    }

    fn restore(&mut self) {
        self.order.truncate(self.pinned);
        for id in 0..self.widths.len() {
            if !self.order[..self.pinned].contains(&id) {
                self.order.push(id);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Change {
    Fit(usize),
    Resize(usize, f32),
    Hide(usize),
    Pin(usize),
    Restore,
    Reset,
}

impl Output {
    fn change_columns(&mut self, change: Change) {
        let Some(set) = self.sets.get_mut(self.active_set) else {
            return;
        };
        let layout = Arc::make_mut(&mut self.layout);
        match change {
            Change::Fit(id) => layout.fit(&self.grid, id),
            Change::Resize(id, width) => layout.resize(id, width),
            Change::Hide(id) => layout.hide(id),
            Change::Restore => layout.restore(),
            Change::Reset => {
                let options = layout.options;
                *layout = Columns::new(&self.grid);
                layout.configure(options)
            }
            Change::Pin(id) => layout.pin(id),
        }
        set.layout = self.layout.clone();
        if !matches!(change, Change::Resize(..) | Change::Fit(_)) {
            self.anchor = None;
            self.selected = None;
            self.copied = false;
            self.visible_rows.take();
            self.scroll.set_offset(Point::default());
        }
    }
}

#[derive(Clone)]
pub(super) struct Resize {
    owner: EntityId,
    doc: usize,
    column: usize,
}
impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

fn dragged_width(initial: f32, origin: f32, x: f32) -> f32 {
    (initial + x - origin).round().clamp(MIN_WIDTH, MAX_WIDTH)
}

impl Output {
    pub(super) fn viewport(&self) -> f32 {
        f32::from(self.rows_scroll.0.borrow().base_handle.bounds().size.width)
    }
    pub(super) fn set_horizontal(&self, x: f32) -> f32 {
        let viewport = self.viewport();
        let max = (self.layout.width() - viewport).max(0.);
        let x = x.clamp(0., max);
        self.scroll.set_offset(point(px(-x), px(0.)));
        x
    }
}
impl Workspace {
    pub(super) fn drag_column(
        &mut self,
        e: &DragMoveEvent<Resize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drag = e.drag(cx);
        if drag.doc != self.doc().id || drag.owner != cx.entity_id() {
            return;
        }
        let out = &mut self.doc_mut().output;
        let Some((j, initial, origin)) = out.resize_start else {
            return;
        };
        if drag.column != j {
            return;
        }
        let width = dragged_width(initial, origin, f32::from(e.event.position.x));
        if out.layout.widths[j] != width {
            out.change_columns(Change::Resize(j, width));
            cx.notify();
        }
    }
    pub(super) fn column_handle(&self, j: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette();
        let data = Resize {
            owner: cx.entity_id(),
            doc: self.doc().id,
            column: j,
        };
        div()
            .id(("resize-column", j))
            .absolute()
            .right_0()
            .top_0()
            .occlude()
            .cursor_col_resize()
            .h_full()
            .w(px(6.))
            .hover(move |d| d.bg(p.blue))
            .tooltip(|w, cx| {
                gpui_component::tooltip::Tooltip::new(tr::column_size_hint()).build(w, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, _| {
                    let out = &mut s.doc_mut().output;
                    out.resize_start = Some((j, out.layout.widths[j], f32::from(e.position.x)));
                }),
            )
            .on_drag(data, |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| drag.clone())
            })
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if e.click_count() == 2 {
                    s.doc_mut().output.change_columns(Change::Fit(j));
                    cx.notify();
                }
            }))
    }

    pub(super) fn column_menu(
        &self,
        mut menu: PopupMenu,
        j: usize,
        view: WeakEntity<Self>,
    ) -> PopupMenu {
        let doc = self.doc();
        let out = &doc.output;
        let id = doc.id;
        let item = |title: String, action: Change| {
            let view = view.clone();
            let grid = out.grid.clone();
            PopupMenuItem::new(title).on_click(move |_, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    if v.doc().id == id && Arc::ptr_eq(&v.doc().output.grid, &grid) {
                        v.doc_mut().output.change_columns(action);
                        cx.notify();
                    }
                });
            })
        };
        let columns = &out.layout;
        let pinned = columns.order[..columns.pinned].contains(&j);
        let hidden = columns.widths.len() - columns.order.len();
        menu = menu
            .separator()
            .item(item(
                if pinned {
                    tr::unpin_column()
                } else {
                    tr::pin_column()
                }
                .into(),
                Change::Pin(j),
            ))
            .item(item(tr::fit_column().into(), Change::Fit(j)))
            .item(
                item(tr::hide_column().into(), Change::Hide(j)).disabled(columns.order.len() == 1),
            );
        if hidden > 0 {
            menu = menu.item(item(tr::restore_columns(hidden), Change::Restore));
        }
        menu.item(item(tr::reset_columns().into(), Change::Reset))
    }
}

#[cfg(test)]
mod tests {
    use super::{Columns, GUTTER};
    use crate::{Source, results::presentation::GridOptions};

    #[test]
    fn grid_font_updates_automatic_sizes_without_moving_manual_columns() {
        let grid = Source::demo()
            .query("SELECT 123456789012345 AS amount, 'sample text' AS label")
            .unwrap();
        let mut columns = Columns::new(&grid);
        let raw = columns.widths[0];
        columns.resize(1, 151.);
        let grouped = GridOptions {
            grouping: crate::results::presentation::Grouping::Space,
            ..Default::default()
        };
        columns.configure(grouped);
        assert!(columns.widths[0] > raw);
        let large = GridOptions {
            font_size: 22,
            ..grouped
        };
        columns.configure(large);
        let measured = columns.widths[0];
        assert_eq!(columns.widths[1], 151.);
        columns.configure(GridOptions::default());
        assert_eq!(columns.widths[0], raw);
        columns.configure(large);
        assert_eq!(columns.widths[0], measured);
        columns.fit(&grid, 1);
        assert_ne!(columns.widths[1], 151.);
    }
    #[test]
    fn scrolling_and_repeated_pointer_events_are_stable() {
        let layout = Columns {
            widths: vec![110.; 20],
            order: (0..20).collect(),
            pinned: 2,
            ..Default::default()
        };
        for offset in [0., 1.5, 50., 220., 650.75] {
            let slots = layout.slots(offset, 600.);
            assert_eq!(slots.iter().find(|c| c.id == 0).unwrap().x, GUTTER);
            assert_eq!(slots.iter().find(|c| c.id == 1).unwrap().x, GUTTER + 110.);
        }
        let widths =
            [410., 432., 432., 205., 432., 410.].map(|x| super::dragged_width(130., 410., x));
        assert_eq!(widths, [130., 152., 152., 62., 152., 130.]);
    }
    #[test]
    fn pin_hide_restore_changes_display_positions_only() {
        let grid = Source::demo()
            .query("SELECT NULL n, 'NULL' t, '' e, 8 z")
            .unwrap();
        let mut layout = Columns::new(&grid);
        assert_eq!(
            grid.rows[0]
                .iter()
                .map(|v| GridOptions::default().display(v, None))
                .collect::<Vec<_>>(),
            ["NULL", "\"NULL\"", "\"\"", "8"]
        );
        layout.pin(2);
        layout.pin(1);
        layout.hide(2);
        assert_eq!(layout.pinned, 1);
        assert_eq!(layout.order, [1, 0, 3]);
        layout.restore();
        assert_eq!(layout.order, [1, 0, 2, 3]);
        layout.pin(1);
        assert_eq!(layout.order, [0, 1, 2, 3]);
        for i in 0..4 {
            layout.hide(i);
        }
        assert_eq!(layout.order, [3]);
        assert_eq!(grid.rows[0][2].text, "");
    }
    #[test]
    fn only_visible_columns_and_frozen_prefix_are_rendered() {
        let mut layout = Columns {
            widths: vec![100.; 1500],
            order: (0..1500).collect(),
            pinned: 0,
            ..Default::default()
        };
        layout.pin(270);
        layout.pin(1499);
        let slots = layout.slots(30000., 600.);
        assert!(slots.len() < 14);
        assert!(
            slots
                .iter()
                .any(|slot| slot.id == 270 && slot.pinned && slot.x == GUTTER)
        );
        assert!(
            slots
                .iter()
                .any(|slot| slot.id == 1499 && slot.pinned && slot.x == 100. + GUTTER)
        );
        assert!(
            slots
                .iter()
                .all(|slot| slot.x + slot.width > -200. && slot.x <= 760.)
        );
        assert_eq!(layout.reveal(0, 30000., 600.), 30000.);
        assert_eq!(layout.reveal(2, 30000., 600.), 0.);
        assert_eq!(layout.reveal(1499, 0., 600.), layout.width() - 600.);
        assert_eq!(layout.frozen(202.), (0, GUTTER));
    }
}
