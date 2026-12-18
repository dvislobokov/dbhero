use super::*;

pub(in crate::results) struct Inline {
    cell: (usize, usize),
    input: Entity<InputState>,
    changed: bool,
    error: Option<String>,
}

// Traversal uses visible row and column order, including pinned columns.
// The returned coordinates are source indices, as required by the edit buffer.
fn next_position(
    rows: &[usize],
    columns: &[usize],
    from: (usize, usize),
    mode: EnterAction,
    back: bool,
    wrap: bool,
    writable: impl Fn(usize, usize) -> bool,
) -> Option<(usize, usize)> {
    let row = rows.iter().position(|&i| i == from.0)?;
    let col = columns.iter().position(|&j| j == from.1)?;
    let stride = match mode {
        EnterAction::Stay => return None,
        EnterAction::NextColumn => 1,
        EnterAction::NextRow => columns.len(),
    };
    let mut pos = row * columns.len() + col;
    loop {
        pos = if back {
            pos.checked_sub(stride)?
        } else {
            pos.checked_add(stride)?
        };
        if mode == EnterAction::NextColumn && !wrap && pos / columns.len() != row {
            return None;
        }
        let i = *rows.get(pos / columns.len())?;
        let j = columns[pos % columns.len()];
        if writable(i, j) {
            return Some((i, j));
        }
    }
}

impl Output {
    pub(in crate::results) fn cell_input(&self, i: usize, j: usize) -> Option<&Entity<InputState>> {
        self.edits
            .inline
            .as_ref()
            .filter(|e| e.cell == (i, j))
            .map(|e| &e.input)
    }

    pub(in crate::results) fn input_error(&self) -> Option<&str> {
        self.edits.inline.as_ref()?.error.as_deref()
    }

    pub(super) fn reveal_cell(&self, (i, j): (usize, usize), cx: &App) {
        if let Some(pos) = self.layout.order.iter().position(|&c| c == j) {
            let scroll = f32::from(-self.scroll.offset().x);
            self.set_horizontal(self.layout.reveal(pos, scroll, self.viewport()));
        }
        if let Some(n) = self.indices(cx).iter().position(|&r| r == i) {
            self.rows_scroll.scroll_to_item(n, ScrollStrategy::Top);
        }
    }
}

impl Workspace {
    pub(in crate::results) fn edit_cell(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((i, j)) = self.doc().output.selected else {
            return;
        };
        if self.prefer_json(i, j) {
            self.open_json(i, j, w, cx);
            return;
        }
        if !self.editable_table(cx) {
            self.inspect_cell(cx);
            return;
        }
        if !self.ensure_edits(cx) {
            return;
        }
        let out = &mut self.doc_mut().output;
        let Some(b) = out.edits.buffer.as_ref() else {
            return;
        };
        if !b.writable(i, j) {
            self.inspect_cell(cx);
            return;
        }
        let value = b
            .change(i)
            .and_then(|c| c.values.get(&j))
            .or_else(|| b.original.rows.get(i).map(|row| &row[j]));
        if matches!(b.target.fields[j].editor, edit::Editor::Enum(_)) {
            let state = super::choices::selector(&b.target.fields[j], value, b.is_insert(i), w, cx);
            self.begin_choice((i, j), state, w, cx);
            return;
        }
        let (initial, hint) = match value {
            None => ("", "DEFAULT"),
            Some(v) if v.kind == db::Kind::Null => ("", "NULL"),
            Some(v) => (v.text.as_str(), ""),
        };
        // A single-line editor must never flatten an existing multiline value.
        if initial.contains(['\n', '\r']) {
            self.edit_selected(false, w, cx);
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(hint)
                .default_value(initial.to_owned())
        });
        cx.subscribe(&input, |s, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(inline) = s
                    .docs
                    .get_mut(s.active)
                    .and_then(|d| d.output.edits.inline.as_mut())
                && inline.input == input
            {
                inline.changed = true;
                inline.error = None;
                cx.notify();
            }
        })
        .detach();
        out.anchor = Some((i, j));
        out.edits.notice = None;
        out.edits.inline = Some(Inline {
            cell: (i, j),
            input: input.clone(),
            changed: false,
            error: None,
        });
        input.update(cx, |v, cx| {
            v.focus(w, cx);
            v.select_all_text(cx);
        });
        cx.notify();
    }

    fn inspect_cell(&mut self, cx: &mut Context<Self>) {
        let out = &mut self.doc_mut().output;
        out.inspect = true;
        out.cell_view = true;
        cx.notify();
    }

    pub(in crate::results) fn finish_cell(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let out = &mut self.doc_mut().output;
        let (Some(b), Some(inline)) = (&mut out.edits.buffer, &mut out.edits.inline) else {
            return true;
        };
        let (i, j) = inline.cell;
        if inline.changed {
            let text = inline.input.read(cx).value();
            let result = b.target.fields[j]
                .parse(&text, b.target.dialect)
                .and_then(|val| b.put_cell(i, j, val));
            if let Err(e) = result {
                inline.error = Some(e.to_string());
                inline.input.update(cx, |v, cx| v.focus(w, cx));
                cx.notify();
                return false;
            }
            out.refresh_draft(Some(i), w, cx);
        } else {
            out.edits.inline = None;
            w.focus(&out.grid_focus);
            cx.notify();
        }
        true
    }

    pub(in crate::results) fn set_cell_null(
        &mut self,
        i: usize,
        j: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_edits(cx) {
            return;
        }
        let out = &mut self.doc_mut().output;
        let Some(b) = &mut out.edits.buffer else {
            return;
        };
        if matches!(b.target.fields[j].editor, edit::Editor::Enum(_)) {
            return;
        }
        match b.put_cell(i, j, db::Cell::null()) {
            Ok(()) => {
                out.selected = Some((i, j));
                out.refresh_draft(Some(i), w, cx)
            }
            Err(err) => {
                out.error = Some(editor::Problem::message(err.to_string()));
                cx.notify();
            }
        }
    }

    pub(in crate::results) fn enter_cell(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.stage_and_move(Preferences::current(cx).grid.enter, false, w, cx);
    }

    pub(in crate::results) fn tab_cell(
        &mut self,
        back: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        w.prevent_default();
        cx.stop_propagation();
        self.stage_and_move(EnterAction::NextColumn, back, w, cx);
    }

    fn stage_and_move(
        &mut self,
        mode: EnterAction,
        back: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let out = &self.doc().output;
        let (Some(edit), Some(b)) = (&out.edits.inline, &out.edits.buffer) else {
            return;
        };
        let next = next_position(
            &out.indices(cx),
            &out.layout.order,
            edit.cell,
            mode,
            back,
            Preferences::current(cx).grid.tab_wrap,
            |i, j| b.writable(i, j),
        );
        if self.finish_cell(w, cx)
            && let Some(next) = next
        {
            let out = &mut self.doc_mut().output;
            if out.indices(cx).contains(&next.0) {
                out.select(next, false, w);
                out.reveal_cell(next, cx);
                self.edit_cell(w, cx);
            }
        }
    }

    pub(super) fn inline_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let out = &mut self.doc_mut().output;
        if out.edits.inline.is_none() {
            return false;
        }
        match key {
            "escape" => {
                out.edits.inline = None;
                w.focus(&out.grid_focus);
                cx.notify();
            }
            "enter" => self.enter_cell(w, cx),
            "tab" if !m.control && !m.platform && !m.alt => self.tab_cell(m.shift, w, cx),
            "s" if m.secondary() => {
                if self.finish_cell(w, cx) && self.doc().output.pending_edits() {
                    self.review_edits(w, cx);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{EnterAction, next_position};
    #[test]
    fn cursor_moves_through_editable_cells_in_visible_order() {
        let next = |from, mode, back, wrap| {
            next_position(&[7, 4, 0], &[3, 1, 2], from, mode, back, wrap, |i, j| {
                i != 4 && j != 1
            })
        };
        assert_eq!(next((7, 3), EnterAction::Stay, false, true), None);
        assert_eq!(
            next((7, 3), EnterAction::NextColumn, false, true),
            Some((7, 2))
        );
        assert_eq!(
            next((7, 2), EnterAction::NextColumn, false, true),
            Some((0, 3))
        );
        assert_eq!(next((7, 2), EnterAction::NextColumn, false, false), None);
        assert_eq!(
            next((0, 3), EnterAction::NextColumn, true, true),
            Some((7, 2))
        );
        assert_eq!(next((0, 3), EnterAction::NextColumn, true, false), None);
        assert_eq!(
            next((7, 2), EnterAction::NextRow, false, false),
            Some((0, 2))
        );
        assert_eq!(next((0, 2), EnterAction::NextRow, false, true), None);
    }
}
