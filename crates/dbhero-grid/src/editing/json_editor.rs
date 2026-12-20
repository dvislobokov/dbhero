//! The JSON document is a private draft. Applying it updates the same table
//! buffer as F2, or returns to the row form. Neither operation runs SQL.
use super::*;
use dbhero_sql::json::{self, Tree};
use gpui_component::input::RopeExt;
use std::collections::HashSet;
use std::time::Duration;

mod view;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    View,
    Cell(usize, usize),
    Form(usize),
}

pub struct Document {
    column: String,
    dialect: Dialect,
    destination: Destination,
    root: edit::JsonRoot,
    original: Option<db::Cell>,
    nullable: bool,
    defaulted: bool,
}

enum Outcome {
    Cancel,
    Apply(db::Cell),
}

#[derive(Default)]
enum Status {
    #[default]
    Checking,
    Valid,
    Error(String),
    Syntax(json::SyntaxError),
    Unset,
}

pub struct JsonEditor {
    doc: Document,
    pub input: Entity<InputState>,
    pub search: Entity<InputState>,
    source: SharedString,
    tree: Option<Arc<Tree>>,
    open: HashSet<usize>,
    selected: usize,
    display_path: SharedString,
    can_copy_sql: bool,
    rows: Arc<Vec<usize>>,
    scroll: UniformListScrollHandle,
    status: Status,
    revision: u64,
    submit_after_check: bool,
    parsing: Option<Task<()>>,
    filtering: Option<Task<()>>,
    formatting: Option<Task<()>>,
    message: Option<&'static str>,
}

impl EventEmitter<Outcome> for JsonEditor {}

pub trait JsonEditorHost: GridHost {
    fn json_field(&self, j: usize) -> Option<&edit::Field> {
        let out = &self.doc().output();
        let field = self
            .tables()
            .get(self.doc().table_index()?)?
            .fields
            .get(j)?;
        (out.grid.columns.get(j) == Some(&field.name)).then_some(field)
    }

    fn json_available(&self, i: usize, j: usize) -> bool {
        let out = &self.doc().output();
        if out.edit_modal() || self.doc().busy() {
            return false;
        }
        let Some(cell) = out.grid.rows.get(i).and_then(|row| row.get(j)) else {
            return false;
        };
        if cell.kind == db::Kind::Document {
            return true;
        }
        // A PostgreSQL array can also look like JSON (for example "{}").
        // In a table the declared type takes precedence over its spelling.
        match self.json_field(j) {
            Some(field) => cell.kind != db::Kind::Binary && field.can_open_json(),
            None => cell.kind == db::Kind::Text,
        }
    }

    fn prefer_json(&self, i: usize, j: usize) -> bool {
        if !self.json_available(i, j) {
            return false;
        }
        let value = &self.doc().output().grid.rows[i][j];
        if value.kind == db::Kind::Document {
            return true;
        }
        if self
            .json_field(j)
            .is_some_and(|f| f.editor.json_root().is_some())
        {
            return true;
        }
        // Ordinary text that happens to start with a brace must stay editable as text.
        value.len() <= 1024 * 1024
            && value.trim_start().starts_with(['{', '['])
            && json::validate(&value.text).is_ok()
    }

    fn open_json(&mut self, i: usize, j: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.json_available(i, j) {
            return;
        }
        let editable = self.editable_table(cx) && self.ensure_edits(cx);
        let out = &self.doc().output();
        let buffer = out.edits.buffer.as_ref();
        let writable = editable
            && buffer.is_some_and(|b| b.writable(i, j) && b.target.fields[j].can_open_json());
        let original = if let Some(b) = buffer
            && b.is_insert(i)
        {
            b.change(i).and_then(|c| c.values.get(&j)).cloned()
        } else {
            Some(out.grid.rows[i][j].clone())
        };
        let doc = Document {
            column: out.grid.columns[j].clone(),
            dialect: self.source().dialect(),
            root: self
                .json_field(j)
                .and_then(|f| f.editor.json_root())
                .unwrap_or_default(),
            destination: if writable {
                Destination::Cell(i, j)
            } else {
                Destination::View
            },
            nullable: writable && buffer.is_some_and(|b| b.target.fields[j].nullable),
            defaulted: buffer.is_some_and(|b| b.target.fields[j].defaulted),
            original,
        };
        self.doc_mut().output_mut().selected = Some((i, j));
        self.show_json(doc, w, cx);
    }

    fn form_json(&mut self, j: usize, w: &mut Window, cx: &mut Context<Self>) {
        let state = &self.doc().output().edits;
        let Some(Modal::Form(form)) = &state.modal else {
            return;
        };
        let entry = &form.fields[j];
        let field = &form.target.fields[j];
        if !field.can_open_json() || state.json.is_some() {
            return;
        }
        let Some(input) = &entry.input else { return };
        let original = match entry.mode {
            Mode::Null => Some(db::Cell::null()),
            Mode::Original if form.row.is_none_or(|r| r >= form.original.rows.len()) => None,
            _ => Some(db::Cell::new(
                input.read(cx).value().to_string(),
                db::Kind::Text,
            )),
        };
        self.show_json(
            Document {
                column: field.name.clone(),
                dialect: form.target.dialect,
                root: field.editor.json_root().unwrap_or_default(),
                destination: Destination::Form(j),
                original,
                nullable: field.nullable,
                defaulted: field.defaulted,
            },
            w,
            cx,
        );
    }

    fn show_json(&mut self, doc: Document, w: &mut Window, cx: &mut Context<Self>) {
        let destination = doc.destination;
        let editor = cx.new(|cx| JsonEditor::new(doc, w, cx));
        cx.subscribe_in(&editor, w, move |s, sender, result: &Outcome, w, cx| {
            let out = &mut s.doc_mut().output_mut();
            if out.edits.json.as_ref() != Some(sender) {
                return;
            }
            if let Outcome::Apply(value) = result {
                match destination {
                    Destination::Cell(i, j) => {
                        let Some(b) = &mut out.edits.buffer else {
                            return;
                        };
                        if let Err(e) = b.put_cell(i, j, value.clone()) {
                            sender.update(cx, |dialog, cx| {
                                dialog.status = Status::Error(e.to_string());
                                cx.notify();
                            });
                            return;
                        }
                        out.refresh_draft(Some(i), w, cx);
                    }
                    Destination::Form(j) => {
                        let Some(Modal::Form(form)) = &mut out.edits.modal else {
                            return;
                        };
                        let field = &mut form.fields[j];
                        let null = value.kind == db::Kind::Null;
                        field.mode = if null { Mode::Null } else { Mode::Value };
                        // Reset the entity so a pending Change cannot undo SQL NULL.
                        field.input = Some(make_input(
                            if null { "" } else { &value.text },
                            "",
                            j,
                            w,
                            cx,
                        ));
                        form.error = None;
                    }
                    Destination::View => return,
                }
            }
            out.edits.json = None;
            if let Destination::Form(j) = destination
                && let Some(Modal::Form(form)) = &out.edits.modal
            {
                form.fields[j].focus(w, cx);
            } else {
                w.focus(&out.grid_focus);
                let editor = sender.clone();
                s.dialogs()
                    .close(cx, move |_| motion::dialog(editor.clone()));
            }
            cx.notify();
        })
        .detach();
        self.doc_mut().output_mut().edits.json = Some(editor);
        cx.notify();
    }
}

impl JsonEditor {
    fn new(doc: Document, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = doc
            .original
            .as_ref()
            .filter(|v| v.kind != db::Kind::Null)
            .map_or("", |v| v.text.as_str());
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr::json_search()));
        let input = cx.new(|cx| {
            let state = InputState::new(w, cx);
            let state = if initial.len() <= 1024 * 1024 {
                state
                    .code_editor("json")
                    .smooth_caret()
                    .line_number(true)
                    .searchable(true)
            } else {
                state.multi_line(true)
            };
            state
                .rows(10)
                .soft_wrap(true)
                .default_value(initial.to_owned())
        });
        cx.subscribe(&input, |s, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                s.changed(false, cx)
            }
        })
        .detach();
        cx.subscribe(&search, |s, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                s.filter(cx)
            }
        })
        .detach();
        if doc.destination == Destination::View {
            search.update(cx, |v, cx| v.focus(w, cx));
        } else {
            input.update(cx, |v, cx| v.focus(w, cx));
        }
        let mut this = Self {
            doc,
            input,
            search,
            source: SharedString::default(),
            tree: None,
            open: HashSet::from([0]),
            selected: 0,
            display_path: SharedString::default(),
            can_copy_sql: false,
            rows: Arc::default(),
            scroll: UniformListScrollHandle::new(),
            status: Status::Checking,
            revision: 0,
            submit_after_check: false,
            parsing: None,
            filtering: None,
            formatting: None,
            message: None,
        };
        this.changed(true, cx);
        this
    }

    fn changed(&mut self, initial: bool, cx: &mut Context<Self>) {
        self.revision += 1;
        let revision = self.revision;
        self.submit_after_check = false;
        self.tree = None;
        self.can_copy_sql = false;
        self.display_path = SharedString::default();
        self.filtering = None;
        self.parsing = None;
        self.message = None;
        self.rows = Arc::default();
        self.source = SharedString::default();
        let text = self.input.read(cx).text().clone();
        if text.len() == 0
            && self
                .doc
                .original
                .as_ref()
                .is_none_or(|c| c.kind == db::Kind::Null)
        {
            self.status = Status::Unset;
            cx.notify();
            return;
        }
        self.status = Status::Checking;
        self.parsing = Some(cx.spawn(async move |this, cx| {
            if !initial {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
            }
            let (source, parsed) = cx
                .background_executor()
                .spawn(async move {
                    let source = SharedString::new(text.to_string());
                    let tree = Tree::parse(&source);
                    (source, tree)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.revision != revision {
                    return;
                }
                s.source = source;
                match parsed {
                    Ok(tree) => {
                        s.tree = tree.map(Arc::new);
                        s.status = match s.doc.root.check(&s.source) {
                            Err(reason) => Status::Error(reason.to_owned()),
                            Ok(()) => Status::Valid,
                        };
                        if std::mem::take(&mut s.submit_after_check)
                            && matches!(s.status, Status::Valid)
                        {
                            s.apply(cx);
                            return;
                        }
                        s.update_selection(s.selected);
                        s.filter(cx);
                    }
                    Err(error) => s.status = Status::Syntax(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        self.filtering = None;
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let query = self.search.read(cx).value();
        if query.is_empty() {
            self.rows = Arc::new(tree.visible(&self.source, &self.open, ""));
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        } else {
            let source = self.source.clone();
            let revision = self.revision;
            self.filtering = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(90))
                    .await;
                let expected = query.clone();
                let rows = cx
                    .background_executor()
                    .spawn(async move { tree.visible(&source, &HashSet::new(), &query) })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    if s.revision != revision || s.search.read(cx).value() != expected {
                        return;
                    }
                    s.rows = Arc::new(rows);
                    s.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn update_selection(&mut self, index: usize) {
        let Some(tree) = self.tree.as_ref() else {
            return;
        };
        let id = if index < tree.nodes.len() { index } else { 0 };
        self.selected = id;
        let path = tree.path(id);
        self.display_path = if path.chars().nth(512).is_some() {
            format!("{}…", path.chars().take(512).collect::<String>()).into()
        } else {
            path.into()
        };
        self.can_copy_sql = tree.can_sql(id, &self.doc.column, self.doc.dialect);
    }

    fn jump(&self, offset: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            let position = input.text().offset_to_position(offset);
            input.set_cursor_position(position, w, cx);
        });
    }

    fn pick(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.tree.as_ref().and_then(|t| t.nodes.get(i)) else {
            return;
        };
        self.message = None;
        if node.children != 0 && self.search.read(cx).text().len() == 0 {
            if !self.open.insert(i) {
                self.open.remove(&i);
            }
            self.rows = Arc::new(
                self.tree
                    .as_ref()
                    .unwrap()
                    .visible(&self.source, &self.open, ""),
            );
        }
        // Select the scalar itself. For strings, leave the quotes in place
        // so typing a replacement does not break the surrounding document.
        let selection = match node.token {
            b'{' | b'[' => node.span.start..node.span.start,
            b'"' => node.span.start + 1..node.span.end - 1,
            _ => node.span.clone(),
        };
        self.update_selection(i);
        self.jump(selection.start, w, cx);
        if !selection.is_empty() {
            self.input.update(cx, |input, cx| {
                let end = input.text().offset_to_position(selection.end);
                input.select_to_position(end, cx);
            });
        }
        cx.notify();
    }

    fn format(&mut self, pretty: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.status, Status::Valid) {
            return;
        }
        let source = self.source.clone();
        let revision = self.revision;
        self.formatting = Some(cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { json::format(&source, pretty) })
                .await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    if s.revision != revision {
                        return;
                    }
                    match result {
                        Ok(value) => s.replace(value, w, cx),
                        Err(_) => {
                            s.message = Some(tr::json_format_large());
                            cx.notify();
                        }
                    }
                })
            });
        }));
    }

    fn replace(&mut self, value: String, w: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |v, cx| {
            if self.doc.destination == Destination::View {
                v.set_value(value, w, cx);
            } else {
                v.select_all_text(cx);
                v.replace(value, w, cx);
            }
            v.set_cursor_position(v.text().offset_to_position(0), w, cx);
        });
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.doc.destination == Destination::View {
            return;
        }
        // A fast Ctrl+Enter can arrive before the debounce timer. Only apply
        // this revision, and only if its background validation succeeds.
        if matches!(self.status, Status::Checking) {
            self.submit_after_check = true;
        } else if matches!(self.status, Status::Valid)
            && self.input.read(cx).text() == self.source.as_ref()
        {
            cx.emit(Outcome::Apply(db::Cell::new(
                self.source.to_string(),
                db::Kind::Text,
            )));
        }
    }

    pub(super) fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        match e.keystroke.key.as_str() {
            "escape" => cx.emit(Outcome::Cancel),
            "enter" | "s" if e.keystroke.modifiers.secondary() => self.apply(cx),
            "f" if e.keystroke.modifiers.secondary() => self.search.update(cx, |v, cx| {
                v.focus(w, cx);
                v.select_all_text(cx)
            }),
            _ => return false,
        }
        true
    }
}

impl<V: GridHost> JsonEditorHost for V {}
