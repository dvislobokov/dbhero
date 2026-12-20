//! Table-only editing. Drafts live on their document and never enter tab history.
use super::*;
use db::edit::{self, Action, Buffer, Plan};
use gpui_component::{input::InputEvent, tooltip::Tooltip};
use std::collections::BTreeMap;

pub mod choices;
pub mod dialog;
pub mod inline;
pub mod json_editor;
pub use choices::ChoicesHost;
pub use dialog::DialogHost;
pub use inline::InlineHost;
pub use json_editor::JsonEditorHost;

#[derive(Default)]
pub struct State {
    pub buffer: Option<Buffer>,
    pub modal: Option<Modal>,
    pub inline: Option<inline::Inline>,
    pub choice: Option<choices::Active>,
    pub json: Option<Entity<json_editor::JsonEditor>>,
    pub saving: bool,
    pub stale: bool,
    pub notice: Option<String>,
}
pub enum Modal {
    Form(Form),
    Review { plan: Box<Plan>, preview: Preview },
    Discard,
}
pub struct Preview {
    pub text: SharedString,
    pub counts: [usize; 3],
    pub endpoint: String,
    pub match_all: bool,
}
pub struct Form {
    pub row: Option<usize>,
    pub original: Arc<Grid>,
    pub target: edit::Target,
    pub fields: Vec<Entry>,
    pub error: Option<String>,
    pub scroll: ScrollHandle,
}
pub struct Entry {
    pub mode: Mode,
    pub input: Option<Entity<InputState>>,
    pub choice: Option<choices::Selector>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Original,
    Value,
    Null,
}

impl Output {
    pub fn editing(&self) -> bool {
        self.pending_edits()
    }
    pub fn writing(&self) -> bool {
        self.edits.saving
    }
    pub fn edit_modal(&self) -> bool {
        self.edits.modal.is_some()
            || self.edits.inline.is_some()
            || self.edits.choice.is_some()
            || self.edits.json.is_some()
    }
    pub fn pending_edits(&self) -> bool {
        self.edit_modal()
            || self
                .edits
                .buffer
                .as_ref()
                .is_some_and(|b| !b.changes.is_empty())
    }
    pub fn change(&self, row: usize) -> Option<&edit::Change> {
        self.edits.buffer.as_ref()?.change(row)
    }
    pub fn refresh_draft<V: GridHost>(
        &mut self,
        focus: Option<usize>,
        w: &mut Window,
        cx: &mut Context<V>,
    ) {
        let Some(buffer) = &self.edits.buffer else {
            return;
        };
        let appended =
            buffer.is_insert(self.grid.rows.len()) && focus == Some(self.grid.rows.len());
        self.grid = buffer.page();
        self.visible_rows.take();
        self.preview.take();
        self.error = None;
        self.copied = false;
        self.anchor = None;
        self.inspect = false;
        self.edits.modal = None;
        self.edits.inline = None;
        self.edits.choice = None;
        self.edits.notice = None;
        let j = self
            .selected
            .map(|(_, j)| j)
            .unwrap_or(self.layout.order[0]);
        self.selected = focus.filter(|&i| i < self.grid.rows.len()).map(|i| (i, j));
        if appended && let Some((i, _)) = self.selected {
            self.filter.update(cx, |v, cx| v.set_value("", w, cx));
            self.rows_scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
        w.focus(&self.grid_focus);
        cx.notify();
    }
}

pub trait EditingHost: GridHost {
    fn editable_table(&self, cx: &App) -> bool {
        self.edit_blocker(cx).is_none()
    }

    fn edit_blocker(&self, cx: &App) -> Option<&'static str> {
        if Self::prefs(cx).grid.read_only {
            return Some(tr::grid_edit_locked());
        }
        let doc = self.doc();
        let Some(index) = doc.data_table() else {
            return Some(tr::edit_table_only());
        };
        let t = &self.tables()[index];
        let out = doc.output();
        if self.source().dialect() == Dialect::Mongo {
            return Some(tr::mongo_read_only());
        }
        if out.edits.stale {
            return Some(tr::edit_stale());
        }
        if doc.busy()
            || out.grid.request.browse.is_none()
            || t.fields.len() != out.grid.columns.len()
        {
            return Some(tr::edit_refresh());
        }
        edit::read_only_reason(t)
    }
    fn ensure_edits(&mut self, cx: &mut Context<Self>) -> bool {
        if self.doc().output().edit_modal() || !self.editable_table(cx) {
            return false;
        }
        if self.doc().output().edits.buffer.is_none() {
            let Some(i) = self.doc().table_index() else {
                return false;
            };
            let buf = Buffer::new(
                self.source(),
                &self.tables()[i],
                self.doc().output().grid.clone(),
            );
            match buf {
                Ok(b) => self.doc_mut().output_mut().edits.buffer = Some(b),
                Err(err) => {
                    self.doc_mut().output_mut().error = Some(Problem::message(err.to_string()));
                    cx.notify();
                    return false;
                }
            }
        }
        let out = &mut self.doc_mut().output_mut();
        out.predicate = None;
        out.export_scope = None;
        true
    }

    fn add_row(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_cell(w, cx) || !self.ensure_edits(cx) {
            return;
        }
        let out = &mut self.doc_mut().output_mut();
        let Some(buffer) = &mut out.edits.buffer else {
            return;
        };
        let fields = &buffer.target.fields;
        let cols = &out.layout.order;
        let Some(&j) = cols
            .iter()
            .find(|&&j| !fields[j].generated && !fields[j].defaulted)
            .or_else(|| cols.iter().find(|&&j| !fields[j].generated))
            .or_else(|| cols.first())
        else {
            return;
        };
        match buffer.put(None, BTreeMap::new()) {
            Ok(i) => {
                out.refresh_draft(Some(i), w, cx);
                out.select((i, j), false, w);
                out.reveal_cell((i, j), cx);
            }
            Err(error) => {
                out.error = Some(Problem::message(error.to_string()));
                cx.notify();
            }
        }
    }

    fn edit_selected(&mut self, add: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.ensure_edits(cx) {
            return;
        }
        let out = &self.doc().output();
        let Some(buffer) = out.edits.buffer.as_ref() else {
            return;
        };
        let selected = if add { None } else { out.selected };
        if !add && selected.is_none() {
            return;
        }
        let row = selected.map(|v| v.0);
        let change = row.and_then(|i| buffer.change(i));
        if change.is_some_and(|v| v.action == Action::Delete) {
            return;
        }
        let insert = row.is_none_or(|i| buffer.is_insert(i));
        let mut fields = Vec::new();
        for (i, f) in buffer.target.fields.iter().enumerate() {
            let edited = change.and_then(|c| c.values.get(&i));
            let original = row.and_then(|r| buffer.original.rows.get(r)).map(|r| &r[i]);
            let value = edited.or(original);
            let mode = if value.is_some_and(|v| v.kind == db::Kind::Null) {
                Mode::Null
            } else if edited.is_some() {
                Mode::Value
            } else {
                Mode::Original
            };
            let choice = if matches!(f.editor, edit::Editor::Enum(_)) {
                Some(choices::selector(f, value, insert, w, cx))
            } else {
                None
            };
            let input = if choice.is_none() {
                let hint = if !insert {
                    ""
                } else if f.generated {
                    tr::edit_automatic()
                } else if f.defaulted {
                    tr::edit_default()
                } else if f.nullable {
                    "NULL"
                } else {
                    tr::edit_required_value()
                };
                let initial = value
                    .filter(|v| v.kind != db::Kind::Null)
                    .map_or("", |v| v.text.as_str());
                let field = make_input(initial, hint, i, w, cx);
                Some(field)
            } else {
                None
            };
            fields.push(Entry {
                mode,
                input,
                choice,
            });
        }
        let columns = &buffer.target.fields;
        let focus = selected
            .map(|v| v.1)
            .or_else(|| columns.iter().position(|f| !f.generated && !f.defaulted))
            .or_else(|| columns.iter().position(|f| !f.generated))
            .or_else(|| (!columns.is_empty()).then_some(0));
        let scroll = ScrollHandle::new();
        if let Some(j) = focus {
            fields[j].focus(w, cx);
            scroll.scroll_to_item(j);
        }
        let form = Form {
            row,
            original: buffer.original.clone(),
            target: buffer.target.clone(),
            fields,
            error: None,
            scroll,
        };
        self.doc_mut().output_mut().edits.modal = Some(Modal::Form(form));
        cx.notify();
    }
    fn stage_row(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let out = &mut self.doc_mut().output_mut();
        let (Some(b), Some(Modal::Form(form))) = (&mut out.edits.buffer, &mut out.edits.modal)
        else {
            return;
        };
        let staged = (|| -> anyhow::Result<usize> {
            let mut values = BTreeMap::new();
            for (i, e) in form.fields.iter().enumerate() {
                if let Some(choice) = &e.choice {
                    if let Some(val) = choices::value(choice, &b.target.fields[i], cx)? {
                        values.insert(i, val);
                    }
                    continue;
                }
                let Some(input) = &e.input else { continue };
                let value = match e.mode {
                    Mode::Original => continue,
                    Mode::Null => db::Cell::null(),
                    Mode::Value => {
                        b.target.fields[i].parse(&input.read(cx).value(), b.target.dialect)?
                    }
                };
                values.insert(i, value);
            }
            b.put(form.row, values)
        })();
        match staged {
            Ok(i) => {
                self.close_edit_panel(cx);
                self.doc_mut().output_mut().refresh_draft(Some(i), w, cx);
            }
            Err(err) => {
                form.error = Some(err.to_string());
                cx.notify();
            }
        }
    }
    fn mark_delete(&mut self, undo: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.ensure_edits(cx) {
            return;
        }
        let out = &mut self.doc_mut().output_mut();
        let (Some(b), Some((i, _))) = (&mut out.edits.buffer, out.selected) else {
            return;
        };
        if undo && b.change(i).is_none() {
            return;
        }
        if undo || b.change(i).is_some_and(|c| c.action == Action::Delete) {
            b.undo(i);
        } else if let Err(e) = b.delete(i) {
            out.error = Some(Problem::message(e.to_string()));
            cx.notify();
            return;
        }
        out.refresh_draft(Some(i), w, cx);
    }
    fn confirm_discard(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let out = &mut self.doc_mut().output_mut();
        if out.writing() || out.edit_modal() {
            return;
        }
        out.edits.modal = Some(Modal::Discard);
        w.focus(&out.grid_focus);
        cx.notify();
    }
    fn discard(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let out = &mut self.doc_mut().output_mut();
        if !matches!(out.edits.modal, Some(Modal::Discard)) || out.writing() {
            return;
        }
        self.close_edit_panel(cx);
        let out = &mut self.doc_mut().output_mut();
        let Some(b) = out.edits.buffer.as_mut() else {
            return;
        };
        b.changes.clear();
        out.refresh_draft(None, w, cx);
        let stale = out.edits.stale;
        out.edits = State {
            stale,
            ..Default::default()
        };
        if stale {
            out.error = Some(Problem::message(tr::edit_stale()));
        }
    }
    fn dismiss_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_edit_panel(cx);
        w.focus(&self.doc().output().grid_focus);
        cx.notify()
    }
    fn review_edits(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if Self::prefs(cx).grid.read_only {
            return;
        }
        let source = self.source().clone();
        let active = self.active();
        let out = self.docs_mut()[active].output_mut();
        if out.writing() || out.edit_modal() || out.edits.stale {
            return;
        }
        let Some(b) = &out.edits.buffer else { return };
        match b.plan() {
            Ok(plan) => {
                let count = |a| b.changes.iter().filter(|c| c.action == a).count();
                let preview = Preview {
                    text: plan.preview().into(),
                    match_all: b.target.keys.is_empty()
                        && b.changes.iter().any(|c| c.action != Action::Insert),
                    counts: [
                        count(Action::Insert),
                        count(Action::Update),
                        count(Action::Delete),
                    ],
                    endpoint: format!(
                        "{}   ·   {}   ·   {}",
                        b.target.dialect.label(),
                        source.endpoint(),
                        source.label()
                    ),
                };
                out.edits.modal = Some(Modal::Review {
                    plan: Box::new(plan),
                    preview,
                });
                w.focus(&out.grid_focus);
            }
            Err(err) => out.error = Some(Problem::message(err.to_string())),
        }
        cx.notify();
    }

    fn commit_edits(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if Self::prefs(cx).grid.read_only {
            return;
        }
        let doc = self.doc();
        let id = doc.id();
        let out = doc.output();
        if out.writing() || out.edits.stale {
            return;
        }
        let Some(plan) = self.close_edit_panel(cx) else {
            return;
        };
        let out = &mut self.doc_mut().output_mut();
        out.edits.saving = true;
        out.error = None;
        w.focus(&out.grid_focus);
        let mut req = out.grid.request.clone();
        let source = self.source().clone();
        let task = cx.background_executor().spawn(async move {
            let count = plan.apply()?;
            let start = Instant::now();
            let cancel = db::Cancel::default();
            let mut rows = source.page(req.clone(), &cancel);
            if req.offset > 0 && rows.as_ref().is_ok_and(|g| g.rows.is_empty()) {
                req.offset = req.offset.saturating_sub(req.limit);
                rows = source.page(req, &cancel);
            }
            Ok::<_, anyhow::Error>((count, rows.map(|grid| Set::new(grid, start))))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| {
                    let Some(doc) = v.docs_mut().iter_mut().find(|doc| doc.id() == id) else {
                        return;
                    };
                    let out = doc.output_mut();
                    out.edits.saving = false;
                    match result {
                        Ok((n, rows)) => {
                            let old = out.edits.buffer.take();
                            match rows {
                                Ok(set) => out.publish(vec![set], true, w, cx),
                                Err(err) => {
                                    if let Some(b) = old {
                                        out.grid = b.original;
                                    }
                                    out.visible_rows.take();
                                    out.preview.take();
                                    out.anchor = None;
                                    out.selected = None;
                                    out.edits.stale = true;
                                    out.error = Some(Problem::message(format!(
                                        "{} {err:#}",
                                        tr::edit_reload_error()
                                    )));
                                }
                            }
                            out.edits.notice = Some(tr::edit_committed(n));
                        }
                        Err(err) => {
                            let unknown = err.downcast_ref::<edit::Unconfirmed>().is_some();
                            out.edits.stale = unknown;
                            let pg = err
                                .downcast_ref::<::postgres::Error>()
                                .and_then(|e| e.as_db_error());
                            let msg = if unknown {
                                tr::edit_commit_unknown()
                            } else if pg.map(|e| e.code())
                                == Some(&::postgres::error::SqlState::INSUFFICIENT_PRIVILEGE)
                            {
                                tr::edit_rights()
                            } else {
                                tr::edit_failed()
                            };
                            let mut detail = Problem::database_message(&err);
                            if let Some(step) = err.downcast_ref::<edit::FailedChange>()
                                && !detail.starts_with(&step.to_string())
                            {
                                detail = format!("{step} {detail}");
                            }
                            out.error = Some(Problem::message(format!("{detail}\n{msg}")));
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
    }
    fn edit_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let out = &self.doc().output();
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if let Some(editor) = out.edits.json.clone() {
            return editor.update(cx, |v, cx| v.key(e, w, cx));
        }
        if out.edits.choice.is_some() {
            return self.choice_key(e, w, cx);
        }
        if out.edits.inline.is_some() {
            return self.inline_key(e, w, cx);
        }
        if let Some(dialog) = &out.edits.modal {
            if matches!(dialog, Modal::Form(form) if form.fields.iter().any(|e| e.choice.as_ref().is_some_and(|v| v.read(cx).is_open())))
            {
                return false;
            }
            if key == "escape" {
                self.dismiss_edit(w, cx);
                return true;
            }
            if matches!(dialog, Modal::Form(_)) && key == "enter" && m.secondary() {
                self.stage_row(w, cx);
                return true;
            }
            return false;
        }
        if !self.editable_table(cx) {
            if key == "f2"
                && !m.shift
                && out.grid_focus.is_focused(w)
                && let Some((i, j)) = out.selected
                && self.prefer_json(i, j)
            {
                self.open_json(i, j, w, cx);
                return true;
            }
            return false;
        }
        if key == "s" && m.secondary() && out.pending_edits() {
            self.review_edits(w, cx);
            return true;
        }
        if !out.grid_focus.is_focused(w) {
            return false;
        }
        match key {
            "insert" if !m.modified() => self.add_row(w, cx),
            "f2" if m.shift => self.edit_selected(false, w, cx),
            "f2" | "enter" if out.selected.is_some() => self.edit_cell(w, cx),
            "delete" => self.mark_delete(false, w, cx),
            "z" if m.secondary() => self.mark_delete(true, w, cx),
            _ => return false,
        }
        true
    }

    fn edit_tools(&self, cx: &Context<Self>) -> Option<Div> {
        let out = &self.doc().output();
        let p = self.palette();
        let bar = row().gap(px(2.));
        if out.writing() {
            return Some(bar.child(glyph("time")).child(tr::edit_progress()));
        }
        if self.doc().busy() || out.grid.request.browse.is_none() {
            return None;
        }
        let n = out.edits.buffer.as_ref().map_or(0, |b| b.changes.len());
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        let discard = || {
            p.button("edit-reset", "close", "")
                .tooltip(|w, cx| Tooltip::new(tr::edit_reset()).build(w, cx))
                .when(n == 0, |d| d.opacity(0.35))
                .when(n > 0, |d| {
                    d.on_click(cx.listener(|s, _, w, cx| s.confirm_discard(w, cx)))
                })
        };
        if let Some(hint) = self.edit_blocker(cx) {
            return Some(
                bar.child(
                    row()
                        .gap_1()
                        .id("edit-readonly")
                        .text_color(p.muted)
                        .child(glyph("shield"))
                        .child(tr::read_only())
                        .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx)),
                )
                .when(n > 0, |bar| bar.child(discard())),
            );
        }
        let change = out.selected.and_then(|(i, _)| out.change(i));
        let active = out.selected.is_some() && !change.is_some_and(|c| c.action == Action::Delete);
        Some(
            bar.child(
                p.button("row-new", "plus", "")
                    .debug_selector(|| "row-new".to_owned())
                    .tooltip(|w, cx| {
                        Tooltip::new(if cfg!(target_os = "macos") {
                            tr::edit_insert()
                        } else {
                            tr::edit_insert_hint()
                        })
                        .build(w, cx)
                    })
                    .on_click(cx.listener(|s, _, w, cx| s.add_row(w, cx))),
            )
            .child(
                p.button("row-remove", "minus", "")
                    .debug_selector(|| "row-remove".to_owned())
                    .tooltip(|w, cx| Tooltip::new(tr::edit_delete_hint()).build(w, cx))
                    .when(!active, |d| d.opacity(0.45))
                    .when(active, |d| {
                        d.on_click(cx.listener(|s, _, w, cx| s.mark_delete(false, w, cx)))
                    }),
            )
            .child(
                p.button("row-revert", "undo", "")
                    .debug_selector(|| "row-revert".to_owned())
                    .when(change.is_none(), |d| d.opacity(0.45))
                    .tooltip(move |w, cx| Tooltip::new(tr::edit_revert_hint(modifier)).build(w, cx))
                    .when(change.is_some(), |d| {
                        d.on_click(cx.listener(|s, _, w, cx| s.mark_delete(true, w, cx)))
                    }),
            )
            .child(discard())
            .child(
                p.button("review-edits", "submit-rows", "")
                    .debug_selector(|| "review-edits".to_owned())
                    .tooltip(move |w, cx| Tooltip::new(tr::edit_review_hint(modifier)).build(w, cx))
                    .when(n == 0, |d| d.opacity(0.35))
                    .when(n > 0, |d| {
                        d.bg(p.selected)
                            .text_color(p.blue)
                            .child(n.to_string())
                            .on_click(cx.listener(|s, _, w, cx| {
                                if s.finish_cell(w, cx) {
                                    s.review_edits(w, cx);
                                }
                            }))
                    }),
            ),
        )
    }
}
impl<V: GridHost> EditingHost for V {}

fn make_input<V: GridHost>(
    initial: &str,
    hint: &str,
    i: usize,
    w: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    let field = cx.new(|cx| {
        InputState::new(w, cx)
            .auto_grow(1, 4)
            .placeholder(hint.to_owned())
            .default_value(initial.to_owned())
    });
    cx.subscribe(&field, move |s, input, event: &InputEvent, cx| {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let active = s.active();
        if let Some(Modal::Form(form)) = s
            .docs_mut()
            .get_mut(active)
            .and_then(|d| d.output_mut().edits.modal.as_mut())
            && let Some(slot) = form.fields.get_mut(i)
            && slot.input.as_ref() == Some(&input)
        {
            slot.mode = Mode::Value;
            form.error = None;
            cx.notify();
        }
    })
    .detach();
    field
}
