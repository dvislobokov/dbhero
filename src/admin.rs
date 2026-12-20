//! Schema changes and access management share a two-step confirmation.
//! Each dialog keeps its own immutable target and never accepts SQL as input.
use crate::designer::messages as ddl;
use dbhero_core::i18n as tr;
use dbhero_editor::Dialect;
use dbhero_engine::{Source, access, alter, create, diagram::TableId};
use dbhero_ui::*;
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Sizable,
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    tooltip::Tooltip,
};

mod fields;
mod permissions;
mod table;
mod view;

use fields::{Controls, Field};
use permissions::AccessEditor;
use table::TableEditor;

#[derive(Clone, Debug)]
pub enum Request {
    Table(TableId, Option<(&'static str, String)>),
    Schema,
    Roles,
    Privileges(access::Target),
}

impl Request {
    fn title(&self, dialect: Dialect) -> &'static str {
        match self {
            Self::Table(..) => tr::modify_table(),
            Self::Schema if dialect.mysql() => tr::new_database(),
            Self::Schema => tr::new_schema(),
            Self::Roles => tr::manage_roles(),
            Self::Privileges(_) => tr::manage_privileges(),
        }
    }

    fn caption(&self, source: &Source) -> String {
        let target = match self {
            Self::Table(id, _) => source.table_name(&id.schema, &id.name),
            Self::Privileges(access::Target::Table { schema, name, .. }) => {
                source.table_name(schema, name)
            }
            Self::Privileges(access::Target::Schema(name)) => source.ident(name),
            _ => String::new(),
        };
        let mut label = format!("{} · {}", source.dialect().label(), source.label());
        if !target.is_empty() {
            label.push_str(" · ");
            label.push_str(&target);
        }
        label
    }

    fn load(self, source: &Source) -> anyhow::Result<Editor> {
        if let Self::Table(id, member) = self {
            let draft = alter::Draft::load(source, &id)?;
            return Ok(Editor::Table(TableEditor::new(draft, member)));
        }
        let target = match &self {
            Self::Privileges(target) => Some(target),
            _ => None,
        };
        let snapshot = access::Snapshot::load(source, target)?;
        Ok(Editor::Access(AccessEditor::new(snapshot, &self)))
    }
}

pub enum Closed {
    Cancelled,
    Unconfirmed,
    Modified { before: TableId, after: TableId },
    Schema(String),
    Access,
}

enum Editor {
    Table(TableEditor),
    Access(AccessEditor),
}

impl Editor {
    fn dirty(&self) -> bool {
        match self {
            Self::Table(t) => t.draft.changed(),
            Self::Access(a) => a.dirty(),
        }
    }

    fn preview(&self) -> anyhow::Result<Preview> {
        match self {
            Self::Table(t) => t.preview(),
            Self::Access(a) => a.preview(),
        }
    }

    fn command(&self) -> anyhow::Result<Command> {
        match self {
            Self::Table(t) => Ok(Command::Table(Box::new(t.draft.clone()))),
            Self::Access(a) => Ok(Command::Access(a.change()?)),
        }
    }
}

enum Command {
    Table(Box<alter::Draft>),
    Access(access::Change),
}

impl Command {
    fn check(&self, source: &Source, expected: &str) -> anyhow::Result<()> {
        let sql = match self {
            Self::Table(draft) => draft.preflight(source)?,
            Self::Access(change) => change.preflight(source)?,
        };
        anyhow::ensure!(!sql.is_empty() && sql == expected, tr::review_changed());
        Ok(())
    }

    fn apply(self, source: &Source) -> anyhow::Result<Closed> {
        match self {
            Self::Table(draft) => {
                draft.apply(source)?;
                let before = draft.original.id;
                let after = TableId::new(&before.schema, draft.name);
                Ok(Closed::Modified { before, after })
            }
            Self::Access(change) => {
                change.apply(source)?;
                Ok(match change {
                    access::Change::CreateSchema { name, .. } => Closed::Schema(name),
                    _ => Closed::Access,
                })
            }
        }
    }
}

#[derive(Default)]
struct Preview {
    sql: String,
    warnings: Vec<String>,
    destructive: bool,
    changes: Vec<(String, String, String)>,
    blocked: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Editing,
    Checking,
    Review,
    Applying,
    Unconfirmed,
    Discard,
}

pub struct Dialog {
    source: Source,
    request: Request,
    p: Palette,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    editor: Option<Editor>,
    fields: Controls,
    generation: usize,
    stage: Stage,
    error: Option<String>,
    busy: Option<Task<()>>,
    preview: Preview,
    sql: Entity<InputState>,
    highlight: Option<Task<()>>,
    expanded: bool,
    copied: bool,
    reviewed: Option<Command>,
    acknowledged: bool,
    confirmation: motion::Layer<Self>,
    list: UniformListScrollHandle,
    scroll: ScrollHandle,
    review_scroll: ScrollHandle,
    search: Entity<InputState>,
}

impl EventEmitter<Closed> for Dialog {}

impl Dialog {
    pub fn new(
        source: Source,
        request: Request,
        light: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        w.focus(&focus);
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr::principal_search()));
        cx.subscribe(&search, |v, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && v.editing()
                && let Some(Editor::Access(a)) = &mut v.editor
            {
                a.filter(input.read(cx).value().as_ref());
                v.list = UniformListScrollHandle::new();
                cx.notify();
            }
        })
        .detach();
        let mut dialog = Self {
            source,
            request,
            p: Palette::new(light),
            focus,
            previous: None,
            search,
            editor: None,
            fields: Controls::default(),
            generation: 0,
            stage: Stage::Editing,
            error: None,
            busy: None,
            reviewed: None,
            preview: Preview::default(),
            highlight: None,
            expanded: true,
            copied: false,
            acknowledged: false,
            confirmation: Default::default(),
            list: UniformListScrollHandle::new(),
            scroll: ScrollHandle::new(),
            review_scroll: ScrollHandle::new(),
            sql: cx.new(|cx| {
                InputState::new(w, cx)
                    .code_editor("sql")
                    .line_number(true)
                    .soft_wrap(true)
                    .rows(5)
            }),
        };
        dialog.load(w, cx);
        dialog
    }

    pub fn applying(&self) -> bool {
        self.stage == Stage::Applying
    }

    pub fn dirty(&self) -> bool {
        self.stage != Stage::Unconfirmed && self.editor.as_ref().is_some_and(Editor::dirty)
    }

    pub fn retire(&mut self) {
        self.busy = None;
        self.highlight = None;
        self.reviewed = None;
        self.generation += 1;
    }

    fn load(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let request = self.request.clone();
        let source = self.source.clone();
        let task = cx
            .background_executor()
            .spawn(async move { request.load(&source).map_err(|e| format!("{e:#}")) });
        self.busy = Some(cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| {
                    v.busy = None;
                    match result {
                        Ok(editor) => {
                            let selected = match &editor {
                                Editor::Table(t) => Some(t.selection_index()),
                                Editor::Access(a) => a.selection_index(),
                            };
                            if let Some(i) = selected {
                                v.list.scroll_to_item(i, ScrollStrategy::Center);
                            }
                            v.editor = Some(editor);
                            v.rebuild(true, w, cx);
                        }
                        Err(error) => v.error = Some(error),
                    }
                    cx.notify();
                })
            });
        }));
        cx.notify();
    }

    fn editing(&self) -> bool {
        self.stage == Stage::Editing && self.editor.is_some()
    }

    fn rebuild(&mut self, focus: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        self.generation += 1;
        self.scroll = ScrollHandle::new();
        self.fields = Controls::new(editor, self.generation, w, cx);
        if focus && let Some(first) = self.fields.first() {
            first.update(cx, |field, cx| field.focus(w, cx));
        } else {
            w.focus(&self.focus);
        }
        self.update_preview(w, cx);
    }

    fn highlight(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.highlight = None;
        self.sql.update(cx, |field, cx| {
            field.set_value(self.preview.sql.clone(), w, cx)
        });
    }

    fn update_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editing() {
            return;
        }
        self.error = None;
        let editor = self.editor.as_ref().unwrap();
        let next = if editor.dirty() {
            editor.preview().unwrap_or_else(|e| Preview {
                blocked: Some(format!("{e:#}")),
                ..Default::default()
            })
        } else {
            Preview::default()
        };
        if next.sql != self.preview.sql {
            self.copied = false;
            self.highlight = Some(cx.spawn_in(w, async move |this, cx| {
                Timer::after(std::time::Duration::from_millis(70)).await;
                let _ = cx.update(|w, cx| this.update(cx, |v, cx| v.highlight(w, cx)));
            }));
        }
        self.preview = next;
        cx.notify();
    }

    fn can_review(&self) -> bool {
        self.editing() && !self.preview.sql.is_empty() && self.preview.blocked.is_none()
    }

    fn review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_review() {
            return;
        }
        let command = match self.editor.as_ref().unwrap().command() {
            Ok(command) => command,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.stage = Stage::Checking;
        self.review_scroll = ScrollHandle::new();
        self.error = None;
        self.acknowledged = false;
        self.expanded = true;
        self.previous = w.focused(cx);
        w.focus(&self.focus);
        if self.highlight.is_some() {
            self.highlight(w, cx)
        }
        let source = self.source.clone();
        let expected = self.preview.sql.clone();
        let check = cx.background_executor().spawn(async move {
            command
                .check(&source, &expected)
                .map(|()| command)
                .map_err(|e| format!("{e:#}"))
        });
        self.busy = Some(cx.spawn_in(w, async move |this, cx| {
            let result = check.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| {
                    if v.stage != Stage::Checking {
                        return;
                    }
                    v.busy = None;
                    match result {
                        Ok(command) => {
                            v.reviewed = Some(command);
                            v.stage = Stage::Review;
                        }
                        Err(error) => {
                            v.back(w, cx);
                            v.error = Some(error);
                        }
                    }
                    cx.notify();
                })
            });
        }));
        cx.notify();
    }

    fn can_apply(&self) -> bool {
        self.stage == Stage::Review
            && self.reviewed.is_some()
            && (!self.preview.destructive || self.acknowledged)
    }

    fn apply(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_apply() {
            return;
        }
        let Some(command) = self.reviewed.take() else {
            return;
        };
        self.stage = Stage::Applying;
        self.error = None;
        w.focus(&self.focus);
        let source = self.source.clone();
        let task = cx.background_executor().spawn(async move {
            command.apply(&source).map_err(|e| {
                (
                    e.is::<create::Unconfirmed>() || e.is::<access::Unconfirmed>(),
                    format!("{e:#}"),
                )
            })
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| match result {
                    Ok(event) => cx.emit(event),
                    Err((uncertain, error)) => {
                        if uncertain {
                            v.stage = Stage::Unconfirmed;
                        } else {
                            v.back(w, cx);
                        }
                        v.error = Some(error);
                        cx.notify();
                    }
                })
            });
        })
        .detach();
        cx.notify();
    }

    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.stage == Stage::Discard {
            let p = self.p;
            self.confirmation
                .close(cx, move |cx| Self::discard_panel(p, cx));
        }
        self.busy = None;
        self.reviewed = None;
        self.stage = Stage::Editing;
        w.focus(self.previous.take().as_ref().unwrap_or(&self.focus));
        cx.notify();
    }

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Applying => (),
            Stage::Review | Stage::Checking | Stage::Discard => self.back(w, cx),
            Stage::Editing if self.dirty() => {
                self.previous = w.focused(cx);
                self.stage = Stage::Discard;
                w.focus(&self.focus);
                cx.notify();
            }
            Stage::Unconfirmed => cx.emit(Closed::Unconfirmed),
            Stage::Editing => cx.emit(Closed::Cancelled),
        }
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => self.dismiss(w, cx),
            "s" | "enter" if key.modifiers.secondary() => self.review(w, cx),
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
    }
}
