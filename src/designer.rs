//! Table design in workspace tabs and the advanced creation dialog.
use crate::Workspace;
use dbhero_editor::Dialect;
use dbhero_engine::{
    self, Source,
    create::{Design, Options, Unconfirmed},
};
use dbhero_ui::*;
use gpui::{prelude::*, *};
use gpui_component::{
    Sizable,
    input::{Input, InputState},
    tooltip::Tooltip,
};
use std::collections::{HashMap, HashSet};

mod draft;
mod form;
pub(crate) mod messages;
pub(crate) mod preview;
mod tab;
mod tab_view;
#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
mod view;

pub(crate) use tab::TableDesigner;

use draft::{Group, Item, Preview};
use form::Form;
use messages as msg;

gpui::actions!(db_hero, [NextProperty, PreviousProperty]);
pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NextProperty, Some("TableDesigner")),
        KeyBinding::new("shift-tab", PreviousProperty, Some("TableDesigner")),
    ]);
}

pub(crate) enum Closed {
    Cancelled,
    Unconfirmed,
    Created(String),
}
impl EventEmitter<Closed> for Designer {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Editing,
    Review,
    Applying,
    Unconfirmed,
    Discard,
}

enum Reference {
    Loading,
    Fields(Vec<String>),
    Failed,
}

pub(crate) struct Designer {
    workspace: Entity<Workspace>,
    source: Source,
    palette: Palette,
    focus: FocusHandle,
    design: Design,
    column_drafts: Vec<draft::ColumnDraft>,
    options: Option<Options>,
    loading_error: Option<String>,
    loading: Option<Task<()>>,
    confirmation: motion::Layer<Self>,
    previous_focus: Option<FocusHandle>,
    stage: Stage,
    selected: Item,
    folded: HashSet<Group>,
    form: Form,
    generation: u64,
    references: HashMap<(String, String), Reference>,
    validation: Option<String>,
    error: Option<String>,
    preview: Entity<InputState>,
    pending_highlight: Option<Task<()>>,
    sql: String,
    expanded: bool,
    copied: bool,
    dirty: bool,
    fields_scroll: ScrollHandle,
    tree_scroll: ScrollHandle,
}

impl Designer {
    pub fn new(
        workspace: Entity<Workspace>,
        schema: String,
        light: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = workspace.read(cx).source.clone();
        let design = Design {
            dialect: source.dialect(),
            schema,
            ..Default::default()
        };
        // Initialize the highlighter before the entrance starts. Only later
        // edits need the debounce used by update_preview.
        let Preview { text, validation } = Preview::for_draft(&design, &[]);
        let focus = cx.focus_handle();
        w.focus(&focus);
        let mut dialog = Self {
            workspace,
            source,
            palette: Palette::new(light),
            focus,
            design,
            column_drafts: Vec::new(),
            options: None,
            loading_error: None,
            loading: None,
            confirmation: Default::default(),
            previous_focus: None,
            stage: Stage::Editing,
            selected: Item::default(),
            folded: HashSet::new(),
            form: Form::default(),
            generation: 0,
            references: HashMap::new(),
            validation,
            error: None,
            pending_highlight: None,
            preview: cx.new(|cx| {
                InputState::new(w, cx)
                    .code_editor("sql")
                    .line_number(true)
                    .soft_wrap(true)
                    .rows(5)
                    .default_value(text.clone())
            }),
            sql: text,
            expanded: true,
            copied: false,
            dirty: false,
            fields_scroll: ScrollHandle::new(),
            tree_scroll: ScrollHandle::new(),
        };
        dialog.load(w, cx);
        dialog
    }

    pub fn applying(&self) -> bool {
        self.stage == Stage::Applying
    }
    pub fn dirty(&self) -> bool {
        self.dirty && self.stage != Stage::Unconfirmed
    }

    // A late metadata result must not focus a field in a closing dialog.
    pub fn retire(&mut self) {
        self.loading = None;
        self.pending_highlight = None;
    }

    fn load(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.loading_error = None;
        let source = self.source.clone();
        let schema = self.design.schema.clone();
        let task = cx
            .background_executor()
            .spawn(async move { Options::load(&source, &schema).map_err(|e| format!("{e:#}")) });
        self.loading = Some(cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| {
                    match result {
                        Ok(options) => {
                            v.options = Some(options);
                            v.rebuild(true, w, cx);
                        }
                        Err(e) => v.loading_error = Some(e),
                    }
                    cx.notify();
                })
            });
        }));
        cx.notify();
    }

    fn can_edit(&self) -> bool {
        self.stage == Stage::Editing && self.options.is_some()
    }

    fn load_reference(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.selected.group != Group::Foreign {
            return;
        }
        let fk = &self.design.foreign_keys[self.selected.index];
        if fk.ref_table.is_empty()
            || (fk.ref_schema == self.design.schema && fk.ref_table == self.design.name)
        {
            return;
        }
        let relation = (fk.ref_schema.clone(), fk.ref_table.clone());
        if self.references.contains_key(&relation) {
            return;
        }
        self.references.insert(relation.clone(), Reference::Loading);
        let source = self.source.clone();
        let key = relation.clone();
        let task = cx.background_executor().spawn(async move {
            match source
                .editor_columns(&[key])
                .ok()
                .and_then(|mut cols| cols.pop())
            {
                Some(columns) if !columns.is_empty() => {
                    Reference::Fields(columns.into_iter().map(|(name, _)| name).collect())
                }
                _ => Reference::Failed,
            }
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |v, cx| {
                    let selected = v.can_edit() && v.selected.group == Group::Foreign && {
                        let fk = &v.design.foreign_keys[v.selected.index];
                        relation.0 == fk.ref_schema && relation.1 == fk.ref_table
                    };
                    v.references.insert(relation, result);
                    if selected {
                        v.rebuild(false, w, cx);
                    }
                })
            });
        })
        .detach();
    }

    fn rebuild(&mut self, focus: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.load_reference(w, cx);
        self.generation += 1;
        self.form = Form::build(self, w, cx);
        if focus {
            self.fields_scroll.set_offset(point(px(0.), px(0.)));
            if let Some(first) = self.form.first.as_ref() {
                first.update(cx, |v, cx| v.focus(w, cx));
            } else {
                w.focus(&self.focus);
            }
        }
        cx.notify();
    }

    fn highlight(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.pending_highlight = None;
        self.preview
            .update(cx, |v, cx| v.set_value(self.sql.clone(), w, cx));
    }

    fn update_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Preview { text, validation } = Preview::for_draft(&self.design, &self.column_drafts);
        self.validation = validation;
        if self.sql != text {
            self.sql = text;
            self.copied = false;
            // Keep validation and the statement current on every edit, but avoid
            // resetting the SQL highlighter for every keystroke in a burst.
            self.pending_highlight = Some(cx.spawn_in(w, async move |this, cx| {
                Timer::after(std::time::Duration::from_millis(70)).await;
                let _ = cx.update(|w, cx| this.update(cx, |v, cx| v.highlight(w, cx)));
            }));
        }
        cx.notify();
    }

    fn changed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dirty = true;
        self.error = None;
        self.update_preview(w, cx);
    }

    fn choose(&mut self, item: Item, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() || item.index >= item.group.count(&self.design) {
            return;
        }
        self.selected = item;
        self.folded.remove(&item.group);
        self.error = None;
        self.rebuild(true, w, cx);
    }

    fn changed_item(&mut self, item: Item, w: &mut Window, cx: &mut Context<Self>) {
        self.changed(w, cx);
        self.choose(item, w, cx);
        self.tree_scroll.scroll_to_item(self.tree_index(item));
    }

    fn add(&mut self, group: Group, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        if !draft::groups(self.design.dialect).any(|g| g == group) {
            return;
        }
        let item = group.append(&mut self.design);
        if group == Group::Columns {
            self.column_drafts.push(Default::default());
        }
        self.changed_item(item, w, cx);
    }

    fn add_id(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        if let Some(item) = draft::quick_id(&mut self.design) {
            self.column_drafts.insert(item.index, Default::default());
            self.folded.remove(&Group::Keys);
            self.changed_item(item, w, cx);
        }
    }

    fn shift(&mut self, delta: isize, w: &mut Window, cx: &mut Context<Self>) {
        let previous = self.selected;
        if self.can_edit() && self.selected.shift(&mut self.design, delta) {
            if previous.group == Group::Columns {
                self.column_drafts.swap(previous.index, self.selected.index);
            }
            self.changed_item(self.selected, w, cx);
        }
    }

    fn remove(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        let previous = self.selected;
        if self.selected.remove(&mut self.design) {
            if previous.group == Group::Columns {
                self.column_drafts.remove(previous.index);
            }
            self.changed_item(self.selected, w, cx);
        } else if self.selected.used(&self.design) {
            self.error = Some(msg::in_use().into());
            cx.notify();
        }
    }

    fn can_review(&self) -> bool {
        self.options.is_some() && self.validation.is_none() && !self.sql.is_empty()
    }

    fn review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() || !self.can_review() {
            return;
        }
        self.error = None;
        if self.pending_highlight.is_some() {
            self.highlight(w, cx);
        }
        self.stage = Stage::Review;
        self.expanded = true;
        self.copied = false;
        w.focus(&self.focus);
        cx.notify();
    }

    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.stage == Stage::Discard {
            let p = self.palette;
            self.confirmation
                .close(cx, move |cx| Self::discard_panel(p, cx));
            self.stage = Stage::Editing;
            w.focus(self.previous_focus.take().as_ref().unwrap_or(&self.focus));
            cx.notify();
            return;
        }
        self.stage = Stage::Editing;
        self.error = None;
        self.rebuild(true, w, cx);
    }

    fn apply(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Stage::Review
            || !self.can_review()
            || !self.options.as_ref().is_some_and(|o| o.can_create)
        {
            return;
        }
        if self.design.sql().as_ref().ok() != Some(&self.sql) {
            self.back(w, cx);
            self.update_preview(w, cx);
            self.error = Some(msg::change_blocked().into());
            return;
        }
        let source = self.source.clone();
        let snapshot = self.design.clone();
        self.stage = Stage::Applying;
        self.error = None;
        w.focus(&self.focus);
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            snapshot
                .apply(&source)
                .map_err(|e| (e.downcast_ref::<Unconfirmed>().is_some(), format!("{e:#}")))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| match result {
                Ok(()) => cx.emit(Closed::Created(msg::created(&v.caption()))),
                Err((uncertain, error)) => {
                    v.stage = if uncertain {
                        Stage::Unconfirmed
                    } else {
                        Stage::Review
                    };
                    v.error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Applying => {}
            Stage::Discard | Stage::Review => self.back(w, cx),
            Stage::Editing if self.dirty => {
                self.previous_focus = w.focused(cx);
                self.stage = Stage::Discard;
                w.focus(&self.focus);
                cx.notify();
            }
            Stage::Unconfirmed => cx.emit(Closed::Unconfirmed),
            _ => cx.emit(Closed::Cancelled),
        }
    }

    fn tab(&mut self, backwards: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.stage == Stage::Discard {
            w.focus(&self.focus);
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        // GPUI tab groups order children but do not wrap at a modal boundary.
        // Handle the action before Root can move focus to the SQL console.
        if backwards {
            w.focus_prev();
        } else {
            w.focus_next();
        }
        if !self.focus.contains_focused(w, cx) || self.preview.focus_handle(cx).is_focused(w) {
            if self.can_edit()
                && let Some(field) = self.form.boundary(backwards, cx)
            {
                w.focus(&field);
            } else {
                w.focus(&self.focus);
            }
        }
        cx.stop_propagation();
        w.prevent_default();
    }

    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            "escape" => self.dismiss(w, cx),
            "insert" if !m.modified() => self.add(Group::Columns, w, cx),
            "s" | "enter" if m.secondary() => self.review(w, cx),
            _ => return,
        }
        cx.stop_propagation();
        w.prevent_default();
    }
}
