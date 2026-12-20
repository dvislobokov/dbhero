use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Area {
    first: usize,
    last: usize,
    left: usize,
    right: usize,
}

impl Area {
    fn between(
        ids: &[usize],
        cols: &[usize],
        a: (usize, usize),
        b: (usize, usize),
    ) -> Option<Self> {
        let row = |i| ids.iter().position(|v| *v == i);
        let (x, y) = (row(a.0)?, row(b.0)?);
        let col = |j| cols.iter().position(|v| *v == j);
        let (left, right) = (col(a.1)?, col(b.1)?);
        Some(Self {
            first: x.min(y),
            last: x.max(y),
            left: left.min(right),
            right: left.max(right),
        })
    }
    pub fn contains(self, n: usize, j: usize) -> bool {
        (self.first..=self.last).contains(&n) && (self.left..=self.right).contains(&j)
    }
    fn copy(self, grid: &Grid, ids: &[usize], cols: &[usize], headers: bool) -> String {
        let mut lines = vec![];
        let visible = &cols[self.left..=self.right];
        if headers {
            lines.push(tsv(visible.iter().map(|&j| grid.columns[j].as_str())));
        }
        for &i in &ids[self.first..=self.last] {
            lines.push(tsv(visible.iter().map(|&j| grid.rows[i][j].text.as_str())));
        }
        lines.join("\n")
    }
}

impl Output {
    pub(super) fn area(&self, ids: &[usize]) -> Option<Area> {
        let end = self.selected?;
        Area::between(ids, &self.layout.order, self.anchor.unwrap_or(end), end)
            .or_else(|| Area::between(ids, &self.layout.order, end, end))
    }
    pub(super) fn select(&mut self, cell: (usize, usize), extend: bool, w: &mut Window) {
        w.focus(&self.grid_focus);
        if !extend || self.anchor.is_none() {
            self.anchor = Some(cell);
        }
        self.selected = Some(cell);
        self.copied = false;
    }
    pub(super) fn clipboard(&self, headers: bool, cx: &App) -> String {
        let ids = self.indices(cx);
        if let Some(area) = self.area(&ids) {
            area.copy(&self.grid, &ids, &self.layout.order, headers)
        } else {
            let cols = &self.layout.order;
            let mut rows = vec![tsv(cols.iter().map(|&j| self.grid.columns[j].as_str()))];
            rows.extend(
                ids.iter()
                    .map(|&i| tsv(cols.iter().map(|&j| self.grid.rows[i][j].text.as_str()))),
            );
            rows.join("\n")
        }
    }
}

pub trait SelectionHost: GridHost {
    fn copy_area(&mut self, headers: bool, cx: &mut Context<Self>) {
        let output = &mut self.doc_mut().output_mut();
        cx.write_to_clipboard(ClipboardItem::new_string(output.clipboard(headers, cx)));
        output.copied = true;
        cx.notify();
    }
    fn grid_shortcut(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let out = &self.doc().output();
        if !out.grid_focus.is_focused(w) || out.plan.visible {
            return false;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if (matches!(key, "c" | "с" | "С") && m.secondary() && !m.alt)
            || (key == "insert" && m.control && !m.alt && !m.shift)
        {
            self.copy_area(m.shift, cx);
            return true;
        }
        if matches!(key, "pageup" | "pagedown") && !m.modified() {
            let read = &out.grid.request;
            if key == "pageup" && read.offset != 0 {
                self.page_to(read.offset.saturating_sub(read.limit), read.limit, w, cx)
            } else if key == "pagedown" && out.grid.truncated {
                self.page_to(read.offset + read.limit, read.limit, w, cx)
            }
            return true;
        }
        let ids = out.indices(cx);
        if ids.is_empty() || out.grid.columns.is_empty() {
            return false;
        }
        let layout = out.layout.clone();
        let cols = &layout.order;
        let last = cols.len() - 1;
        let (i, col) = out.selected.unwrap_or((ids[0], cols[0]));
        let j = cols.iter().position(|&i| i == col).unwrap_or(0);
        let n = ids.iter().position(|&id| id == i).unwrap_or(0);
        let out = &mut self.doc_mut().output_mut();
        match key {
            "a" | "ф" | "Ф" if m.secondary() && !m.alt => {
                out.anchor = Some((ids[0], cols[0]));
                out.selected = Some((*ids.last().unwrap(), cols[last]));
            }
            "escape" => {
                out.selected = None;
                out.anchor = None;
                out.inspect = false;
            }
            "enter" => {
                out.inspect = true;
                out.cell_view = true;
            }
            "up" | "down" | "left" | "right" | "home" | "end" => {
                let (next, col) = match key {
                    "up" => (n.saturating_sub(1), j),
                    "down" => ((n + 1).min(ids.len() - 1), j),
                    "left" => (n, j.saturating_sub(1)),
                    "right" => (n, (j + 1).min(last)),
                    "home" => (n, 0),
                    _ => (n, last),
                };
                out.select((ids[next], cols[col]), m.shift, w);
                if n != next {
                    out.rows_scroll.scroll_to_item(
                        next,
                        if next > n {
                            ScrollStrategy::Bottom
                        } else {
                            ScrollStrategy::Top
                        },
                    );
                }
                let scroll = out.scroll.offset();
                let offset = layout.reveal(col, f32::from(-scroll.x), out.viewport());
                out.set_horizontal(offset);
            }
            _ => return false,
        }
        cx.notify();
        true
    }
}
impl<V: GridHost> SelectionHost for V {}

#[cfg(test)]
mod tests {
    use super::Area;
    use dbhero_engine::Source;
    #[test]
    fn backwards_selection_follows_visible_order() {
        let g = Source::demo()
            .query("SELECT 1 a, 2 b,3 c UNION ALL SELECT 4,5,6 UNION ALL SELECT 7,8,9")
            .unwrap();
        let rows = [2, 0];
        let area = Area::between(&rows, &[0, 1, 2], (0, 2), (2, 1)).unwrap();
        assert_eq!(area.copy(&g, &rows, &[0, 1, 2], true), "b\tc\n8\t9\n2\t3");
        let cols = [2, 0];
        let pinned = Area::between(&rows, &cols, (0, 0), (2, 2)).unwrap();
        assert_eq!(pinned.copy(&g, &rows, &cols, true), "c\ta\n9\t7\n3\t1");
        assert!(Area::between(&rows, &[0, 1, 2], (1, 1), (2, 0)).is_none());
    }
}
