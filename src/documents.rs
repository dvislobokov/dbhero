use super::*;
use dbhero_core::i18n as tr;
use gpui_component::{
    IconName,
    button::{Button, ButtonVariants},
    input::InputEvent,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
};
use std::{collections::HashMap, path::PathBuf};

pub struct Console {
    pub session: dbhero_engine::console::Session,
    pub validation: Option<Task<()>>,
    pub schema: Option<String>,
    pub schema_revision: u64,
    pub editor: Entity<InputState>,
    pub history: run::Journal,
    pub show_history: bool,
    pub path: Option<PathBuf>,
    pub saved: String,
    pub dirty: bool,
}

pub enum Content {
    Sql(Box<Console>),
    /// Local ShowPlanXML. Never owns an editor or a database session.
    PlanFile(PathBuf),
    Monitor(Box<crate::monitor::Dashboard>),
    Diagram(Box<crate::diagram::Diagram>),
    Table {
        index: usize,
        page: Page,
    },
    Designer(Box<crate::designer::TableDesigner>),
}

pub struct Document {
    pub id: usize,
    pub name: String,
    pub pinned: bool,
    pub content: Content,
    pub output: dbhero_grid::Output,
    pub job: Option<run::Job>,
    pub member_focus: Option<(&'static str, String)>,
    pub scroll_to_member: std::cell::Cell<bool>,
    pub structure_scroll: ScrollHandle,
}

impl Document {
    pub fn console(
        id: usize,
        name: String,
        sql: String,
        dialect: dbhero_editor::Dialect,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let view = cx.weak_entity();
        let editor = cx.new(|cx| {
            let mut input = InputState::new(w, cx)
                .code_editor(dialect.highlight_language())
                .smooth_caret()
                .line_number(true)
                .rows(6)
                .default_value(sql.clone());
            dbhero_editor::attach(&mut input, view, id);
            input
        });
        cx.subscribe_in(&editor, w, move |s, input, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(c) = s
                    .docs
                    .iter_mut()
                    .find(|d| d.id == id)
                    .and_then(Document::sql_mut)
            {
                let dirty = input.read(cx).text() != c.saved.as_str();
                if dirty != c.dirty {
                    c.dirty = dirty;
                    cx.notify()
                }
                s.validate_later(id, cx);
                s.save_tabs_later(cx);
            }
            if s.doc().id == id {
                s.completion_event(event, input, w, cx);
            }
        })
        .detach();
        Self {
            id,
            name,
            pinned: false,
            content: Content::Sql(Box::new(Console {
                session: Default::default(),
                schema: None,
                schema_revision: 0,
                validation: None,
                editor,
                history: run::Journal::new(Preferences::current(cx).history_size),
                show_history: false,
                path: None,
                saved: sql,
                dirty: false,
            })),
            output: dbhero_grid::Output::new(w, cx),
            job: None,
            member_focus: None,
            scroll_to_member: Default::default(),
            structure_scroll: ScrollHandle::new(),
        }
    }
    pub fn plan_file(
        id: usize,
        path: PathBuf,
        plan: dbhero_grid::explain::Plan,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut output = dbhero_grid::Output::new(w, cx);
        output.plan.context = name.clone();
        output.plan.visible = true;
        output.plan.state = dbhero_grid::explain::PlanState::Ready(plan);
        Self {
            id,
            name,
            pinned: false,
            content: Content::PlanFile(path),
            output,
            job: None,
            member_focus: None,
            scroll_to_member: Default::default(),
            structure_scroll: ScrollHandle::new(),
        }
    }

    pub fn table(
        id: usize,
        index: usize,
        table: &Table,
        page: Page,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        Self {
            id,
            name: format!("{}.{}", table.schema, table.name),
            pinned: false,
            content: Content::Table { index, page },
            output: dbhero_grid::Output::new(w, cx),
            job: None,
            member_focus: None,
            scroll_to_member: Default::default(),
            structure_scroll: ScrollHandle::new(),
        }
    }
    pub fn new_designer(
        id: usize,
        source: Source,
        schema: String,
        original: Option<dbhero_engine::diagram::TableId>,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let name = match &original {
            Some(t) => format!("{}.{}", t.schema, t.name),
            None => tr::designer_new_table().to_owned(),
        };
        let designer = crate::designer::TableDesigner::new(id, source, schema, original, w, cx);
        Self {
            id,
            name,
            pinned: false,
            content: Content::Designer(Box::new(designer)),
            output: dbhero_grid::Output::new(w, cx),
            job: None,
            member_focus: None,
            scroll_to_member: Default::default(),
            structure_scroll: ScrollHandle::new(),
        }
    }
    pub fn monitor(id: usize, w: &mut Window, cx: &mut Context<Workspace>) -> Self {
        Self {
            id,
            name: tr::statistics().into(),
            pinned: false,
            content: Content::Monitor(Box::default()),
            output: dbhero_grid::Output::new(w, cx),
            job: None,
            member_focus: None,
            scroll_to_member: Default::default(),
            structure_scroll: ScrollHandle::new(),
        }
    }
    pub fn is_sql(&self) -> bool {
        matches!(self.content, Content::Sql(_))
    }
    pub fn is_plan_file(&self) -> bool {
        matches!(self.content, Content::PlanFile(_))
    }
    pub fn session_status(&self) -> Option<dbhero_engine::console::Status> {
        let Content::Sql(console) = &self.content else {
            return None;
        };
        console.session.status()
    }
    pub fn transaction_open(&self) -> bool {
        self.session_status().is_some_and(|s| s.transaction)
    }
    pub fn is_monitor(&self) -> bool {
        matches!(self.content, Content::Monitor(_))
    }
    pub fn focus_member(&mut self, member: Option<(&'static str, String)>) {
        self.scroll_to_member.set(member.is_some());
        self.member_focus = member;
    }
    pub fn sql_mut(&mut self) -> Option<&mut Console> {
        match &mut self.content {
            Content::Sql(c) => Some(c),
            _ => None,
        }
    }
    pub fn table_index(&self) -> Option<usize> {
        match self.content {
            Content::Table { index, .. } => Some(index),
            _ => None,
        }
    }
    pub fn is_designer(&self) -> bool {
        matches!(self.content, Content::Designer(_))
    }
    pub fn designer(&self) -> Option<&crate::designer::TableDesigner> {
        match &self.content {
            Content::Designer(d) => Some(d),
            _ => None,
        }
    }
    pub fn dirty(&self) -> bool {
        match &self.content {
            Content::Sql(c) => c.dirty,
            Content::Designer(d) => d.dirty(),
            _ => false,
        }
    }
}

// Stage the whole batch until every prompt and save has succeeded.
pub(super) struct CloseRequest {
    keep: Option<usize>,
    targets: HashMap<usize, Approval>,
}

#[derive(Default)]
struct Approval {
    discard: Option<SharedString>,
    busy: bool,
    transaction: bool,
    designer_discard: bool,
}

impl CloseRequest {
    fn others(keep: usize, tabs: impl Iterator<Item = (usize, bool)>) -> Self {
        Self {
            keep: Some(keep),
            targets: tabs
                .filter(|&(id, pinned)| id != keep && !pinned)
                .map(|(id, _)| (id, Approval::default()))
                .collect(),
        }
    }

    fn includes(&self, id: usize, pinned: bool) -> bool {
        self.targets.contains_key(&id) && (self.keep.is_none() || !pinned)
    }
}

#[cfg(test)]
mod tests {
    use super::CloseRequest;

    #[test]
    fn close_others_keeps_target_pins_and_tabs_added_while_saving() {
        let batch = CloseRequest::others(2, [(1, true), (2, false), (3, false)].into_iter());
        assert!(!batch.includes(1, true));
        assert!(!batch.includes(2, false));
        assert!(batch.includes(3, false));
        assert!(!batch.includes(3, true));
        assert!(!batch.includes(4, false));
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
    New,
    Open,
    Save,
    SaveAs,
    Duplicate,
    Rename,
    Pin,
    Left,
    Right,
    Close,
    CloseOthers,
    Restore,
    Snapshot,
    Refresh,
}

impl Workspace {
    pub fn doc(&self) -> &Document {
        &self.docs[self.active]
    }
    pub fn doc_mut(&mut self) -> &mut Document {
        &mut self.docs[self.active]
    }
    pub fn allocate_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    // Imported plans are transient results. Both workspace files and crash
    // recovery omit them and use indices in the remaining tab order.
    pub(super) fn saved_active(&self) -> usize {
        self.docs
            .iter()
            .take(self.active + 1)
            .filter(|d| !d.is_plan_file())
            .count()
            .saturating_sub(1)
    }

    pub fn activate(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_completion(cx);
        self.pause_monitor();
        if let Some(doc) = self.docs.get_mut(self.active) {
            doc.output.export_scope = None;
        }
        self.rename = None;
        self.parameters = None;
        self.definition = None;
        self.dialogs = Default::default();
        if let Some(index) = self.docs[i].table_index() {
            self.load_table(index, cx);
        }
        self.active = i;
        self.save_tabs_later(cx);
        self.tab_scroll.scroll_to_item(i);
        match &self.docs[i].content {
            Content::Sql(c) if !c.show_history => c.editor.update(cx, |v, cx| v.focus(w, cx)),
            Content::Table { index, .. } => {
                self.current = Some(*index);
                w.focus(&self.tree_focus);
            }
            Content::Sql(c) => c.history.focus(w, cx),
            Content::PlanFile(_) => w.focus(&self.docs[i].output.grid_focus),
            Content::Monitor(_) => {
                w.focus(&self.docs[i].output.grid_focus);
                self.resume_monitor(cx);
            }
            Content::Diagram(view) => {
                w.focus(&view.focus);
                self.resume_diagram(cx);
            }
            Content::Designer(d) => {
                if let Some(bound) = &d.table_name {
                    bound.input.update(cx, |v, cx| v.focus(w, cx));
                } else {
                    w.focus(&self.tree_focus);
                }
            }
        }
        cx.notify()
    }
    pub fn add_doc(&mut self, doc: Document, w: &mut Window, cx: &mut Context<Self>) {
        let index = if doc.pinned {
            self.docs.partition_point(|d| d.pinned)
        } else {
            self.docs.len()
        };
        self.docs.insert(index, doc);
        self.activate(index, w, cx)
    }
    pub fn new_console(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.add_console(String::new(), None, w, cx);
    }
    pub fn add_console(
        &mut self,
        sql: String,
        schema: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = loop {
            let name = tr::console_name(self.next_console);
            self.next_console += 1;
            if !self.docs.iter().any(|d| d.name == name) {
                break name;
            }
        };
        let mut doc =
            Document::console(self.allocate_id(), name, sql, self.source.dialect(), w, cx);
        if self.source.pg() {
            doc.sql_mut().unwrap().schema = schema;
        }
        self.add_doc(doc, w, cx)
    }
    pub fn open_table(
        &mut self,
        index: usize,
        requested: Option<Page>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_table_with(index, requested, None, w, cx);
    }
    pub fn open_table_with(
        &mut self,
        index: usize,
        requested: Option<Page>,
        browse: Option<dbhero_engine::browse::Browse>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.table_index() == Some(index))
        {
            if let Some(next) = requested
                && let Content::Table { page, .. } = &mut self.docs[i].content
            {
                *page = next
            }
            self.activate(i, w, cx);
        } else {
            let id = self.allocate_id();
            let doc = Document::table(
                id,
                index,
                &self.tables[index],
                requested.unwrap_or(Page::Data),
                w,
                cx,
            );
            self.add_doc(doc, w, cx);
        }
        if let Some(browse) = browse {
            self.browse_table(index, browse, w, cx);
        } else if matches!(
            self.doc().content,
            Content::Table {
                page: Page::Data,
                ..
            }
        ) && !self.doc().output.started
        {
            self.run(w, cx);
        }
    }
    pub fn open_table_designer(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some((schema, id)) = self.tables.get(index).filter(|t| !t.view).map(|table| {
            (
                table.schema.clone(),
                dbhero_engine::diagram::TableId::new(&table.schema, &table.name),
            )
        }) else {
            return;
        };
        if let Some(i) = self.docs.iter().position(|d| {
            d.designer()
                .is_some_and(|v| v.original.as_ref() == Some(&id))
        }) {
            self.activate(i, w, cx);
            return;
        }
        let doc_id = self.allocate_id();
        let source = self.source.clone();
        let doc = Document::new_designer(doc_id, source, schema, Some(id), w, cx);
        self.add_doc(doc, w, cx);
    }
    pub fn open_new_table_designer(
        &mut self,
        schema: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc_id = self.allocate_id();
        let source = self.source.clone();
        let doc = Document::new_designer(doc_id, source, schema, None, w, cx);
        self.add_doc(doc, w, cx);
    }
    pub(crate) fn close_doc(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.continue_close(
            CloseRequest {
                keep: None,
                targets: HashMap::from([(id, Approval::default())]),
            },
            w,
            cx,
        );
    }

    pub(super) fn continue_close(
        &mut self,
        mut request: CloseRequest,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if request
            .keep
            .is_some_and(|id| !self.docs.iter().any(|d| d.id == id))
        {
            return;
        }
        for doc in &self.docs {
            let id = doc.id;
            if !request.includes(id, doc.pinned) {
                continue;
            }
            if doc.output.pending_edits() || doc.output.writing() {
                let i = self.docs.iter().position(|d| d.id == id).unwrap();
                self.activate(i, w, cx);
                let _reply = w.prompt(
                    PromptLevel::Warning,
                    if self.doc().output.writing() {
                        tr::edit_wait()
                    } else {
                        tr::edit_pending()
                    },
                    None,
                    &[tr::back()],
                    cx,
                );
                return;
            }
            let approval = &request.targets[&id];
            let draft = match &doc.content {
                Content::Sql(c) if c.dirty => Some(c.editor.read(cx).value()),
                _ => None,
            };
            let sql_dirty = draft.is_some() && draft != approval.discard;
            let designer_dirty = match &doc.content {
                Content::Designer(d) => d.dirty() && !approval.designer_discard,
                _ => false,
            };
            let dirty = sql_dirty || designer_dirty;
            let busy = doc.busy() && !approval.busy;
            let transaction = doc.transaction_open() && !approval.transaction;
            let mut message = match (dirty, busy) {
                (false, false) if !transaction => continue,
                (false, false) => "",
                (true, _) if designer_dirty => tr::designer_unsaved(),
                (true, false) => tr::unsaved_sql(),
                (false, true) => tr::busy_close(),
                (true, true) => tr::busy_unsaved(),
            }
            .to_owned();
            if transaction {
                if !message.is_empty() {
                    message.push(' ');
                }
                message.push_str(tr::console_discard_detail());
            }
            let transaction = doc.transaction_open();
            let answers: &[&str] = if sql_dirty && !self.history.failed {
                &[tr::save_file(), tr::keep_history(), tr::cancel()]
            } else if sql_dirty {
                &[tr::save(), tr::discard(), tr::cancel()]
            } else if designer_dirty {
                &[tr::designer_discard(), tr::cancel()]
            } else {
                &[tr::close(), tr::cancel()]
            };
            let reply = w.prompt(
                PromptLevel::Warning,
                &tr::close_question(&doc.name),
                Some(&message),
                answers,
                cx,
            );
            let busy = doc.busy();
            cx.spawn_in(w, async move |this, cx| {
                let answer = reply.await;
                let _ = cx.update(|w, cx| {
                    this.update(cx, |s, cx| match (sql_dirty, answer) {
                        (true, Ok(0)) => {
                            request.targets.insert(
                                id,
                                Approval {
                                    discard: None,
                                    busy,
                                    transaction,
                                    designer_discard: false,
                                },
                            );
                            s.save_sql(id, false, Some(request), w, cx);
                        }
                        (true, Ok(1)) | (false, Ok(0)) => {
                            request.targets.insert(
                                id,
                                Approval {
                                    discard: draft,
                                    busy,
                                    transaction,
                                    designer_discard: designer_dirty,
                                },
                            );
                            s.continue_close(request, w, cx);
                        }
                        _ => (),
                    })
                });
            })
            .detach();
            return;
        }

        let active = request.keep.unwrap_or_else(|| self.doc().id);
        let closed = self
            .docs
            .iter()
            .enumerate()
            .filter_map(|(i, d)| request.includes(d.id, d.pinned).then_some(i))
            .collect();
        self.record_closed(closed, cx);
        self.docs.retain(|d| !request.includes(d.id, d.pinned));
        if self.docs.is_empty() {
            self.new_console(w, cx);
        } else {
            let next = self
                .docs
                .iter()
                .position(|d| d.id == active)
                .unwrap_or_else(|| self.active.min(self.docs.len() - 1));
            self.activate(next, w, cx);
        }
    }

    fn finish_rename(&mut self, cx: &mut Context<Self>) {
        if let Some((id, input)) = self.rename.take() {
            let name = input.read(cx).value().trim().to_owned();
            if !name.is_empty()
                && let Some(doc) = self.docs.iter_mut().find(|d| d.id == id)
            {
                doc.name = name;
                self.save_tabs_later(cx);
            }
        }
        cx.notify()
    }

    pub(crate) fn command(
        &mut self,
        id: usize,
        cmd: Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else {
            return;
        };
        match cmd {
            Command::New => self.new_console(w, cx),
            Command::Open => self.open_files(false, w, cx),
            Command::Save | Command::SaveAs => {
                self.save_sql(id, matches!(cmd, Command::SaveAs), None, w, cx)
            }
            Command::Snapshot => self.save_layout(w, cx),
            Command::Restore => self.open_files(true, w, cx),
            Command::Close => self.close_doc(id, w, cx),
            Command::CloseOthers => {
                let request = CloseRequest::others(id, self.docs.iter().map(|d| (d.id, d.pinned)));
                self.continue_close(request, w, cx);
            }
            Command::Refresh => {
                self.activate(i, w, cx);
                if self.doc().diagram().is_some() {
                    self.refresh_diagram(cx);
                } else if self.doc().is_monitor() {
                    self.refresh_monitor(w, cx);
                } else if let Some(index) = self.doc().table_index() {
                    if let Content::Table { page, .. } = &mut self.doc_mut().content {
                        *page = Page::Data;
                    }
                    self.current = Some(index);
                    self.run(w, cx);
                }
            }
            Command::Duplicate => {
                let Content::Sql(c) = &self.docs[i].content else {
                    return;
                };
                let sql = c.editor.read(cx).value().to_string();
                let schema = c.schema.clone();
                let name = tr::copy_title(&self.docs[i].name);
                let mut doc =
                    Document::console(self.allocate_id(), name, sql, self.source.dialect(), w, cx);
                if let Some(c) = doc.sql_mut() {
                    c.schema = schema;
                    c.saved.clear();
                    c.dirty = !c.editor.read(cx).value().is_empty();
                }
                self.add_doc(doc, w, cx);
            }
            Command::Rename => {
                if !self.docs[i].is_sql() {
                    return;
                }
                self.activate(i, w, cx);
                let field = input(tr::console_title(), &self.docs[i].name, w, cx);
                field.update(cx, |v, cx| v.focus(w, cx));
                self.rename = Some((id, field));
                cx.notify()
            }
            Command::Pin => {
                let mut doc = self.docs.remove(i);
                doc.pinned = !doc.pinned;
                self.add_doc(doc, w, cx);
            }
            Command::Left | Command::Right => {
                let j = if matches!(cmd, Command::Left) {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(self.docs.len() - 1)
                };
                if self.docs[j].pinned == self.docs[i].pinned {
                    self.docs.swap(i, j);
                    self.activate(j, w, cx);
                }
            }
        }
    }

    pub fn shortcut(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if self.doc().output.export_scope.is_some() {
            if key == "escape" {
                self.doc_mut().output.export_scope = None;
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if self.diagram_shortcut(e, w, cx) || self.edit_key(e, w, cx) {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        if self.doc().output.edit_modal() {
            return;
        }
        if self.definition.is_some() {
            if key == "escape" {
                self.dismiss_definition(w, cx);
            } else {
                return;
            }
        } else if self.generator.is_some() {
            if key == "escape" {
                self.dismiss_generator(cx);
            } else {
                return;
            }
        } else if self.model_export.is_some() {
            if key == "escape" {
                self.dismiss_model_export(cx);
            } else {
                return;
            }
        } else if self.query_builder.is_some() {
            if key == "escape" {
                self.dismiss_query_builder(w, cx);
            } else {
                return;
            }
        } else if self.parameters.is_some() {
            if key == "escape" {
                self.dismiss_parameters(w, cx);
            } else {
                return;
            }
        } else if self.grid_shortcut(e, w, cx) {
            // Grid shortcuts compete with input bindings only when the sheet has focus.
        } else if key == "escape" && self.doc().busy() && !self.completion.visible() {
            self.stop_job(cx);
        } else if self.rename.is_some() {
            match key {
                "enter" => self.finish_rename(cx),
                "escape" => {
                    self.rename = None;
                    cx.notify()
                }
                _ => return,
            }
            self.activate(self.active, w, cx);
        } else if (key == "h" && m.secondary() && m.alt)
            || (key == "escape" && matches!(&self.doc().content,Content::Sql(c) if c.show_history))
        {
            self.toggle_history(w, cx);
        } else if key == "f12" && !m.modified() {
            self.go_to_object(w, cx);
        } else if key == "l" && m.secondary() && m.alt {
            self.format_sql(w, cx);
        } else if key == "space"
            && (m.control || m.platform)
            && let Content::Sql(c) = &self.doc().content
            && !c.show_history
        {
            if m.shift {
                self.request_signature(w, cx);
            } else {
                self.request_completion(w, cx);
            }
        } else if key == "tab" && m.control {
            let n = self.docs.len();
            self.activate((self.active + if m.shift { n - 1 } else { 1 }) % n, w, cx)
        } else if key == "enter" && self.tree_focus.is_focused(w) && !m.modified() {
            if let Some(i) = self.current {
                self.open_table(i, None, w, cx);
            }
        } else if key == "f2" && !m.modified() {
            self.command(self.doc().id, Command::Rename, w, cx);
        } else if key == "f5" && !self.doc().is_sql() && !self.doc().is_plan_file() {
            self.command(self.doc().id, Command::Refresh, w, cx);
        } else if m.secondary() && !m.alt {
            match key {
                "t" if m.shift => self.reopen_tab(0, w, cx),
                "t" => self.new_console(w, cx),
                "w" => self.close_doc(self.doc().id, w, cx),
                "o" => self.open_files(false, w, cx),
                "k" if !m.shift => self.open_command_palette(w, cx),
                "p" if m.shift => self.open_command_palette(w, cx),
                "s" if self.doc().is_sql() => self.save_sql(self.doc().id, m.shift, None, w, cx),
                "enter" => {
                    // This handler also sees keys from the result filter and history.
                    // Only the focused SQL editor can submit a statement.
                    let Content::Sql(c) = &self.doc().content else {
                        return;
                    };
                    if c.show_history || !c.editor.read(cx).focus_handle(cx).is_focused(w) {
                        return;
                    }
                    self.request_batch(
                        if m.shift {
                            run::Mode::Script
                        } else {
                            run::Mode::Current
                        },
                        w,
                        cx,
                    );
                }
                _ => return,
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    fn menu(
        doc: &Document,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let view = cx.weak_entity();
        let (id, sql, pinned) = (doc.id, doc.is_sql(), doc.pinned);
        let plan_file = doc.is_plan_file();

        move |mut menu, w, cx| {
            let closed = view
                .upgrade()
                .map(|v| v.read(cx).history.labels())
                .unwrap_or_default();
            let has_others = view
                .upgrade()
                .is_some_and(|v| v.read(cx).docs.iter().any(|d| d.id != id && !d.pinned));
            let item = |title: &'static str, cmd: Command| {
                let view = view.clone();
                PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = view.update(cx, |s, cx| s.command(id, cmd, w, cx));
                })
            };
            menu = menu
                .item(item(tr::new_console(), Command::New))
                .item(item(tr::open_sql_dialog(), Command::Open));
            if sql {
                menu = menu
                    .item(item(tr::save_sql(), Command::Save))
                    .item(item(tr::save_sql_as(), Command::SaveAs))
                    .separator()
                    .item(item(tr::rename(), Command::Rename))
                    .item(item(tr::duplicate(), Command::Duplicate));
            } else if !plan_file {
                menu = menu.item(item(tr::refresh_data(), Command::Refresh));
            }
            menu = menu
                .separator()
                .item(item(
                    if pinned { tr::unpin() } else { tr::pin() },
                    Command::Pin,
                ))
                .item(item(tr::move_left(), Command::Left))
                .item(item(tr::move_right(), Command::Right))
                .item(item(tr::close_tab(), Command::Close))
                .item(item(tr::close_others(), Command::CloseOthers).disabled(!has_others));
            if !closed.is_empty() {
                let view = view.clone();
                menu = menu.submenu(tr::recently_closed(), w, cx, move |mut list, _, _| {
                    for (i, label) in closed.iter().enumerate() {
                        let view = view.clone();
                        let title = if i == 0 {
                            format!(
                                "{label}    {}",
                                if cfg!(target_os = "macos") {
                                    "⌘⇧T"
                                } else {
                                    "Ctrl+Shift+T"
                                }
                            )
                        } else {
                            label.clone()
                        };
                        list = list.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                            let _ = view.update(cx, |s, cx| s.reopen_tab(i, w, cx));
                        }));
                    }
                    list.scrollable(true)
                });
            }
            menu.separator()
                .item(item(tr::save_tabs_dialog(), Command::Snapshot))
                .item(item(tr::open_tabs_dialog(), Command::Restore))
        }
    }

    pub fn tabs(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let mut tabs = row()
            .flex_1()
            .min_w_0()
            .gap_0()
            .h_full()
            .id("document-tabs")
            .track_scroll(&self.tab_scroll)
            .overflow_x_scroll();
        for (i, d) in self.docs.iter().enumerate() {
            let id = d.id;
            let icon = if d.pinned {
                "pin"
            } else if d.busy() {
                "time"
            } else if d.is_monitor() {
                "activity"
            } else if d.is_plan_file() {
                "schema"
            } else if d.diagram().is_some() {
                "diagram"
            } else if d.is_designer() {
                "columns"
            } else if let Some(k) = d.table_index() {
                if self.tables[k].view { "panel" } else { "grid" }
            } else {
                "code"
            };
            let active = i == self.active;
            let mut tab = row()
                .id(("tab", id))
                .h_full()
                .px_3()
                .flex_none()
                .cursor_pointer()
                .when(!active, |tab| tab.hover(move |e| e.bg(p.hover)))
                .border_t_2()
                .border_color(if active { p.blue } else { rgba(0) })
                .when(active, |e| {
                    e.bg(p.bg)
                        .when(p.light, |e| e.font_weight(FontWeight::SEMIBOLD))
                })
                .when(!active && p.light, |e| e.text_color(p.muted))
                .child(glyph(icon).text_color(if active { p.blue } else { p.muted }));
            if let Some((_, field)) = self.rename.as_ref().filter(|(k, _)| *k == id) {
                tab = tab
                    .child(div().w(px(150.)).child(Input::new(field).small()))
                    .child(
                        p.button(("rename-ok", id), "check", "")
                            .px_0()
                            .on_click(cx.listener(|s, _, _, cx| s.finish_rename(cx))),
                    );
            } else {
                tab = tab
                    .child(div().max_w(px(185.)).truncate().child(d.name.clone()))
                    .when(d.dirty() || d.output.pending_edits(), |e| {
                        e.child(div().rounded_full().size(px(6.)).bg(p.blue))
                    })
                    .when(!d.pinned, |e| {
                        e.child(p.button(("close-doc", id), "close", "").px_0().on_click(
                            cx.listener(move |s, _, w, cx| {
                                cx.stop_propagation();
                                s.close_doc(id, w, cx)
                            }),
                        ))
                    })
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        if e.click_count() >= 2 && s.docs[i].is_sql() {
                            s.command(id, Command::Rename, w, cx)
                        } else {
                            s.activate(i, w, cx)
                        }
                    }));
            }
            tabs = tabs.child(
                div()
                    .id(("doc-menu", id))
                    .h_full()
                    .flex_none()
                    .child(tab.context_menu(Self::menu(d, cx))),
            );
        }
        row()
            .h(px(40.))
            .gap_1()
            .pr_2()
            .flex_none()
            .bg(dbhero_ui::panel_tint(p.panel, cx))
            .border_b_1()
            .border_color(p.line)
            .child(tabs)
            .child(
                p.button("new-console", "plus", self.source.dialect().console_label())
                    .text_color(p.blue)
                    .on_click(cx.listener(|s, _, w, cx| s.new_console(w, cx))),
            )
            .child(
                Button::new("tab-actions")
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .dropdown_menu_with_anchor(Corner::TopRight, Self::menu(self.doc(), cx)),
            )
            .child(
                p.button("command-palette", "search", "")
                    .tooltip(|w, cx| {
                        gpui_component::tooltip::Tooltip::new(tr::palette_hint()).build(w, cx)
                    })
                    .on_click(cx.listener(|s, _, w, cx| s.open_command_palette(w, cx))),
            )
            .child(
                p.button(
                    "density",
                    "density",
                    if self.compact {
                        tr::compact()
                    } else {
                        tr::normal()
                    },
                )
                .text_color(p.muted)
                .on_click(cx.listener(|s, _, _, cx| {
                    s.compact = !s.compact;
                    cx.notify()
                })),
            )
    }
}
