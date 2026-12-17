use super::*;
use gpui_component::{
    IconName,
    button::{Button, ButtonVariants},
    input::InputEvent,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
};
use std::{collections::HashMap, path::PathBuf};

pub struct Console {
    pub dialect: Option<editor::Dialect>,
    pub editor: Entity<InputState>,
    pub history: Vec<String>,
    pub show_history: bool,
    pub path: Option<PathBuf>,
    pub saved: String,
    pub dirty: bool,
}

impl Console {
    pub fn execution_sql(
        &self,
        native: editor::Dialect,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> String {
        self.editor.update(cx, |input, cx| {
            if let Some(selected) = input.selected_text_range(false, w, cx)
                && !selected.range.is_empty()
            {
                return input
                    .text_for_range(selected.range, &mut None, w, cx)
                    .unwrap_or_default();
            }
            editor::statement(&input.value(), input.cursor(), native).to_owned()
        })
    }

    pub fn set_dialect(&mut self, dialect: Option<editor::Dialect>, cx: &mut Context<Workspace>) {
        self.dialect = dialect;
        self.editor.update(cx, |v, cx| {
            v.set_highlighter(
                if dialect == Some(editor::Dialect::Mongo) {
                    "javascript"
                } else {
                    "sql"
                },
                cx,
            )
        })
    }
}
pub enum Content {
    Sql(Console),
    Table { index: usize, page: Page },
}

pub struct Document {
    pub id: usize,
    pub name: String,
    pub pinned: bool,
    pub content: Content,
    pub output: results::Output,
    pub busy: bool,
}

impl Document {
    pub fn console(
        id: usize,
        name: String,
        sql: String,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let view = cx.weak_entity();
        let editor = cx.new(|cx| {
            let mut input = InputState::new(w, cx)
                .code_editor("sql")
                .smooth_caret()
                .line_number(true)
                .rows(6)
                .default_value(sql.clone());
            editor::attach(&mut input, view, id);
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
            content: Content::Sql(Console {
                dialect: None,
                editor,
                history: vec![],
                show_history: false,
                path: None,
                saved: sql,
                dirty: false,
            }),
            output: results::Output::new(w, cx),
            busy: false,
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
            output: results::Output::new(w, cx),
            busy: false,
        }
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
    pub fn dirty(&self) -> bool {
        matches!(&self.content,Content::Sql(c) if c.dirty)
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
enum Command {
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
    pub fn activate(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_completion(cx);
        self.rename = None;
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
            _ => w.blur(),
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
        let name = loop {
            let name = format!("Консоль {}", self.next_console);
            self.next_console += 1;
            if !self.docs.iter().any(|d| d.name == name) {
                break name;
            }
        };
        let doc = Document::console(self.allocate_id(), name, String::new(), w, cx);
        self.add_doc(doc, w, cx)
    }
    pub fn open_table(
        &mut self,
        index: usize,
        requested: Option<Page>,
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
        if matches!(
            self.doc().content,
            Content::Table {
                page: Page::Data,
                ..
            }
        ) && self.doc().output.sql.is_empty()
        {
            self.run(w, cx);
        }
    }
    pub fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_completion(cx);
        let doc = &mut self.docs[self.active];
        if doc.busy {
            return;
        }
        let sql = match &mut doc.content {
            Content::Table { index, .. } => self.tables[*index].sql(),
            Content::Sql(c) => {
                if c.dialect.is_some_and(|d| d != self.language.native) {
                    return;
                }
                let sql = c.execution_sql(self.language.native, w, cx);
                if self.source.pg()
                    && let Some((analyze, _)) = explain::prefix(&sql)
                {
                    return self.request_plan(analyze, w, cx);
                }
                if c.history.last() != Some(&sql) {
                    c.history.push(sql.clone());
                    if c.history.len() > 30 {
                        c.history.remove(0);
                    }
                }
                c.show_history = false;
                sql
            }
        };
        doc.output.filter.update(cx, |v, cx| v.set_value("", w, cx));
        doc.output.clear();
        doc.output.sql = sql.clone();
        doc.busy = true;
        // A tab can have only one in-flight request. IDs are never reused on close or reorder.
        let id = doc.id;
        let source = self.source.clone();
        let start = Instant::now();
        let task = cx
            .background_executor()
            .spawn(async move { source.query(&sql) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if let Some(doc) = s.docs.iter_mut().find(|d| d.id == id) {
                    doc.output.complete(result, start);
                    doc.busy = false;
                    cx.notify()
                }
            });
        })
        .detach();
        cx.notify()
    }

    fn close_doc(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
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
            let approval = &request.targets[&id];
            let draft = match &doc.content {
                Content::Sql(c) if c.dirty => Some(c.editor.read(cx).value()),
                _ => None,
            };
            let dirty = draft.is_some() && draft != approval.discard;
            let busy = doc.busy && !approval.busy;
            let message = match (dirty, busy) {
                (false, false) => continue,
                (true, false) => "Есть несохранённый SQL.",
                (false, true) => {
                    "Запрос ещё выполняется. При закрытии его результат будет потерян."
                }
                (true, true) => {
                    "Есть несохранённый SQL. При закрытии результат выполняющегося запроса будет потерян."
                }
            };
            let answers: &[&str] = if dirty && !self.history.failed {
                &["Сохранить в файл", "Оставить в истории", "Отмена"]
            } else if dirty {
                &["Сохранить", "Не сохранять", "Отмена"]
            } else {
                &["Закрыть", "Отмена"]
            };
            let reply = w.prompt(
                PromptLevel::Warning,
                &format!("Закрыть «{}»?", doc.name),
                Some(message),
                answers,
                cx,
            );
            let busy = doc.busy;
            cx.spawn_in(w, async move |this, cx| {
                let answer = reply.await;
                let _ = cx.update(|w, cx| {
                    this.update(cx, |s, cx| match (dirty, answer) {
                        (true, Ok(0)) => {
                            request.targets.insert(
                                id,
                                Approval {
                                    discard: None,
                                    busy,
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

    fn command(&mut self, id: usize, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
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
                if let Some(index) = self.doc().table_index() {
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
                let dialect = c.dialect;
                let name = format!("{} · копия", self.docs[i].name);
                let mut doc = Document::console(self.allocate_id(), name, sql, w, cx);
                if let Some(c) = doc.sql_mut() {
                    c.set_dialect(dialect, cx);
                    c.saved.clear();
                    c.dirty = !c.editor.read(cx).value().is_empty();
                }
                self.add_doc(doc, w, cx);
            }
            Command::Rename => {
                if self.docs[i].table_index().is_some() {
                    return;
                }
                self.activate(i, w, cx);
                let field = input("Название консоли", &self.docs[i].name, w, cx);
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
        if self.rename.is_some() {
            match key {
                "enter" => self.finish_rename(cx),
                "escape" => {
                    self.rename = None;
                    cx.notify()
                }
                _ => return,
            }
            self.activate(self.active, w, cx);
        } else if key == "space"
            && (m.control || m.platform)
            && let Content::Sql(c) = &self.doc().content
            && !c.show_history
        {
            self.request_completion(w, cx);
        } else if key == "tab" && m.control {
            let n = self.docs.len();
            self.activate((self.active + if m.shift { n - 1 } else { 1 }) % n, w, cx)
        } else if key == "enter" && self.tree_focus.is_focused(w) && !m.modified() {
            if let Some(i) = self.current {
                self.open_table(i, None, w, cx);
            }
        } else if key == "f2" && !m.modified() {
            self.command(self.doc().id, Command::Rename, w, cx);
        } else if key == "f5" && self.doc().table_index().is_some() {
            self.command(self.doc().id, Command::Refresh, w, cx);
        } else if m.secondary() && !m.alt {
            match key {
                "t" if m.shift => self.reopen_tab(0, w, cx),
                "t" => self.new_console(w, cx),
                "w" => self.close_doc(self.doc().id, w, cx),
                "o" => self.open_files(false, w, cx),
                "s" if self.doc().table_index().is_none() => {
                    self.save_sql(self.doc().id, m.shift, None, w, cx)
                }
                "enter" if self.doc().table_index().is_none() => self.run(w, cx),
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
        let (id, sql, pinned) = (doc.id, doc.table_index().is_none(), doc.pinned);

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
                .item(item("Новая SQL-консоль", Command::New))
                .item(item("Открыть SQL…", Command::Open));
            if sql {
                menu = menu
                    .item(item("Сохранить SQL", Command::Save))
                    .item(item("Сохранить SQL как…", Command::SaveAs))
                    .separator()
                    .item(item("Переименовать", Command::Rename))
                    .item(item("Дублировать", Command::Duplicate));
            } else {
                menu = menu.item(item("Обновить данные", Command::Refresh));
            }
            menu = menu
                .separator()
                .item(item(
                    if pinned {
                        "Открепить"
                    } else {
                        "Закрепить"
                    },
                    Command::Pin,
                ))
                .item(item("Сдвинуть влево", Command::Left))
                .item(item("Сдвинуть вправо", Command::Right))
                .item(item("Закрыть вкладку", Command::Close))
                .item(
                    item("Закрыть остальные вкладки", Command::CloseOthers).disabled(!has_others),
                );
            if !closed.is_empty() {
                let view = view.clone();
                menu = menu.submenu(
                    "Недавно закрытые",
                    w,
                    cx,
                    move |mut list, _, _| {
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
                            list =
                                list.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                                    let _ = view.update(cx, |s, cx| s.reopen_tab(i, w, cx));
                                }));
                        }
                        list.scrollable(true)
                    },
                );
            }
            menu.separator()
                .item(item("Сохранить набор вкладок…", Command::Snapshot))
                .item(item("Открыть набор вкладок…", Command::Restore))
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
            } else if d.busy {
                "time"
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
                .hover(move |e| e.bg(p.hover))
                .border_t_2()
                .border_color(if active { p.blue } else { p.panel })
                .when(active, |e| e.bg(p.bg))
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
                    .when(d.dirty(), |e| {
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
                        if e.click_count() >= 2 && s.docs[i].table_index().is_none() {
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
            .bg(p.panel)
            .border_b_1()
            .border_color(p.line)
            .child(tabs)
            .child(
                p.button("new-console", "plus", "SQL")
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
                p.button(
                    "density",
                    "density",
                    if self.compact {
                        "Компактно"
                    } else {
                        "Обычно"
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
