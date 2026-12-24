use super::*;
use dbhero_core::i18n as tr;
mod schema_actions;
mod settings;
pub(crate) use settings::Preferences;
mod databases;
mod saved;
mod tree;
use connect::Manager;
use databases::Opening;
use tree::{Branches, Tree};

pub struct OpenConnections;
impl EventEmitter<OpenConnections> for Workspace {}

#[derive(Clone, Copy)]
pub enum ShellAction {
    OpenSettings,
    ToggleTheme,
}
pub struct ShellRequest(pub ShellAction);
impl EventEmitter<ShellRequest> for Workspace {}
impl Workspace {
    pub(super) fn open_connections(
        &mut self,
        _: &ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(OpenConnections)
    }
}

pub enum ManagerEvent {
    Close,
    Activate(uuid::Uuid),
    Remove(uuid::Uuid),
    Connected(String, Entity<Workspace>, Option<uuid::Uuid>),
}
impl EventEmitter<ManagerEvent> for Manager {}

struct Session {
    parent: Option<EntityId>,
    profile: Option<uuid::Uuid>,
    opening: std::collections::HashMap<String, Opening>,
    name: String,
    view: Entity<Workspace>,
    branches: Branches,
    _subscriptions: [Subscription; 3],
}

pub struct Shell {
    sessions: Vec<Session>,
    saved: saved::SavedConnections,
    store: profiles::Store,
    active: usize,
    manager: Option<Entity<Manager>>,
    designer: Option<Entity<designer::Designer>>,
    administration: Option<Entity<admin::Dialog>>,
    preferences: settings::Preferences,
    settings: Option<settings::Dialog>,
    dialogs: motion::Layer<Self>,
    settings_unreadable: bool,
    tree: Tree,
}

impl Shell {
    pub fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::open(profiles::Store::default(), w, cx)
    }

    fn open(store: profiles::Store, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let loaded = settings::Preferences::load(&store);
        let settings_unreadable = loaded.is_err();
        if settings_unreadable {
            tracing::warn!("Could not read settings.json");
        }
        let preferences = loaded.unwrap_or_default();
        preferences.apply(cx);
        dbhero_ui::apply_backdrop(preferences.surface(), w, cx);
        let mut shell = Self::empty(store, preferences, settings_unreadable, w, cx);
        shell.demo(w, cx);
        shell.reload_saved(cx);
        if !shell.saved.visible.is_empty() {
            shell.set_connection_open(0, false, cx);
        }
        shell
    }

    fn empty(
        store: profiles::Store,
        preferences: Preferences,
        settings_unreadable: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            sessions: vec![],
            saved: Default::default(),
            store,
            active: 0,
            manager: None,
            designer: None,
            administration: None,
            preferences,
            settings: None,
            dialogs: Default::default(),
            settings_unreadable,
            tree: Tree::new(w, cx),
        }
    }
    fn demo(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let src = Source::demo();
        let tables = catalog::Prepared::new(&src, src.catalog().expect("Схема демобазы"));
        let history = history::History::load(&src, &self.store);
        let label = src.label();
        let view = cx.new(|cx| Workspace::new(src, tables, history, self.preferences.light, w, cx));
        self.add(label, view, None, w, cx)
    }
    fn add(
        &mut self,
        name: String,
        view: Entity<Workspace>,
        profile: Option<uuid::Uuid>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self.attach(name, view, None, w, cx);
        self.sessions[index].profile = profile;
        self.select(index, w, cx);
        if !self.tree.find.read(cx).value().is_empty() {
            self.tree.query.clear();
            self.tree.find.update(cx, |v, cx| v.set_value("", w, cx));
            self.search_changed(cx);
        }
        self.reindex(cx);
        self.tree
            .scroll
            .scroll_to_item_strict(self.tree.rows.root(self.active), ScrollStrategy::Top);
    }
    fn attach(
        &mut self,
        name: String,
        view: Entity<Workspace>,
        parent: Option<EntityId>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let subscription = cx.subscribe_in(&view, w, |s, _, _: &OpenConnections, w, cx| {
            s.manage(connect::Start::Connections, w, cx)
        });
        let request = cx.subscribe_in(&view, w, |s, _, event: &ShellRequest, w, cx| {
            match event.0 {
                ShellAction::OpenSettings => s.open_settings(w, cx),
                ShellAction::ToggleTheme => s.toggle_theme(w, cx),
            }
        });
        let changed = cx.subscribe_in(&view, w, |s, view, event: &catalog::Changed, w, cx| {
            if let Some(session) = s.sessions.iter_mut().find(|it| it.view == *view) {
                if let Some(map) = &event.0 {
                    session.branches.sync(map, &view.read(cx).catalog);
                    view.update(cx, |v, cx| session.branches.restore(v, cx));
                }
                if event.0.is_some() || view.read(cx).catalog.refresh_error.is_some() {
                    s.resume_hit(view, w, cx);
                }
                if s.tree.enter_waiting {
                    s.open_first_hit(w, cx);
                }
                s.reindex(cx);
            }
        });
        let mut branches = Branches::new(view.read(cx));
        if let Some(owner) = parent
            && let Some(root) = self.sessions.iter().find(|it| it.view.entity_id() == owner)
        {
            branches.set_root(root.branches.is_open());
        }
        self.sessions.push(Session {
            parent,
            profile: None,
            opening: Default::default(),
            name,
            view,
            branches,
            _subscriptions: [subscription, changed, request],
        });
        let index = self.sessions.len() - 1;
        let session = &self.sessions[index];
        session.view.update(cx, |v, cx| {
            if session.branches.is_open() {
                session.branches.restore(v, cx);
            } else {
                v.cancel_hidden(|_, _| false);
            }
        });
        self.search_attached(index, cx);
        index
    }
    fn select(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.designer.is_some() || self.administration.is_some() {
            return;
        }
        if self.active != index
            && let Some(old) = self.sessions.get(self.active)
        {
            old.view.update(cx, |v, _| v.pause_monitor());
        }
        self.active = index;
        w.set_window_title(&format!("{} — DB Hero", self.sessions[index].name));
        self.sessions[index]
            .view
            .update(cx, |v, cx| v.activate(v.active, w, cx));
        cx.notify()
    }
    pub fn should_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let admin = self.administration.as_ref().map(|d| d.read(cx));
        if admin.is_some_and(|d| d.applying()) {
            let _reply = w.prompt(
                PromptLevel::Warning,
                tr::admin_wait(),
                None,
                &[tr::back()],
                cx,
            );
            return false;
        }
        let admin_draft = admin.is_some_and(|d| d.dirty());
        let designer = self.designer.as_ref().map(|d| d.read(cx));
        if designer.is_some_and(|d| d.applying()) {
            let _reply = w.prompt(
                PromptLevel::Warning,
                designer::messages::wait(),
                None,
                &[tr::back()],
                cx,
            );
            return false;
        }
        let draft = designer.is_some_and(|d| d.dirty());
        let docs = || self.sessions.iter().flat_map(|s| &s.view.read(cx).docs);
        if docs().any(|d| d.output.writing()) {
            let _reply = w.prompt(
                PromptLevel::Warning,
                tr::edit_wait(),
                None,
                &[tr::back()],
                cx,
            );
            return false;
        }
        let pending = docs().any(|d| d.output.pending_edits());
        let transaction = docs().any(Document::transaction_open);
        let mut saved = true;
        for session in &self.sessions {
            saved &= session.view.update(cx, |v, cx| v.flush_tabs(cx));
        }
        let busy = self
            .sessions
            .iter()
            .any(|session| session.view.read(cx).docs.iter().any(|d| d.busy()));
        if saved && !busy && !pending && !draft && !admin_draft && !transaction {
            return true;
        }
        let mut notices = Vec::new();
        if transaction {
            notices.push(tr::console_discard_detail());
        }
        if admin_draft {
            notices.push(tr::admin_unsaved());
        }
        if draft {
            notices.push(designer::messages::unsaved());
        }
        if !saved {
            notices.push(tr::unsaved_tabs());
        } else if busy {
            notices.push(tr::busy_exit());
        }
        if pending {
            notices.push(tr::edit_unsaved());
        }
        let answer = w.prompt(
            PromptLevel::Warning,
            tr::exit_question(),
            Some(&notices.join(" ")),
            &[tr::back(), tr::quit_anyway()],
            cx,
        );
        cx.spawn_in(w, async move |_, cx| {
            if matches!(answer.await, Ok(1)) {
                let _ = cx.update(|w, _| w.remove_window());
            }
        })
        .detach();
        false
    }
    // Disconnecting and removing a connection must protect the same child workspaces.
    fn disconnect_notice(
        &self,
        id: EntityId,
        notice: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let docs = || {
            self.sessions
                .iter()
                .filter(|s| s.belongs_to(id))
                .flat_map(|s| &s.view.read(cx).docs)
        };
        if docs().any(|d| d.output.writing()) {
            let _reply = w.prompt(
                PromptLevel::Warning,
                tr::edit_wait(),
                None,
                &[tr::back()],
                cx,
            );
            return None;
        }
        let pending = docs().any(|d| d.output.pending_edits());
        let transaction = docs().any(Document::transaction_open);
        let mut saved = true;
        for session in self.sessions.iter().filter(|s| s.belongs_to(id)) {
            saved &= session.view.update(cx, |v, cx| v.flush_tabs(cx));
        }
        let message = if !saved {
            tr::disconnect_unsaved()
        } else {
            notice
        };
        let message = if pending {
            format!("{message} {}", tr::edit_unsaved())
        } else {
            message.to_owned()
        };
        Some(if transaction {
            format!("{message} {}", tr::console_discard_detail())
        } else {
            message
        })
    }

    fn disconnect(&mut self, id: EntityId, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.sessions.iter().position(|v| v.view.entity_id() == id) {
            let active = self.sessions[self.active].view.entity_id();
            self.sessions.retain(|v| !v.belongs_to(id));
            self.reindex(cx);
            if self.sessions.is_empty() {
                self.demo(w, cx);
            } else {
                let next = self
                    .sessions
                    .iter()
                    .position(|v| v.view.entity_id() == active)
                    .unwrap_or(i.min(self.sessions.len() - 1));
                self.select(next, w, cx);
            }
        }
    }

    fn close(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.sessions[index].view.entity_id();
        let Some(message) = self.disconnect_notice(id, tr::disconnect_notice(), w, cx) else {
            return;
        };
        let reply = w.prompt(
            PromptLevel::Warning,
            &tr::disconnect_question(&self.sessions[index].name),
            Some(&message),
            &[tr::cancel(), tr::close()],
            cx,
        );
        cx.spawn_in(w, async move |this, cx| {
            if matches!(reply.await, Ok(1)) {
                let _ = cx.update(|w, cx| this.update(cx, |s, cx| s.disconnect(id, w, cx)));
            }
        })
        .detach()
    }
    fn create_table(&mut self, s: usize, schema: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.has_dialog()
            || !dbhero_engine::create::supports(
                self.sessions[s].view.read(cx).source.dialect(),
                &schema,
            )
        {
            return;
        }
        self.select(s, w, cx);
        let workspace = self.sessions[s].view.clone();
        let dialog = cx.new(|cx| {
            designer::Designer::new(
                workspace.clone(),
                schema.clone(),
                self.preferences.light,
                w,
                cx,
            )
        });
        cx.subscribe_in(
            &dialog,
            w,
            move |shell, view, event: &designer::Closed, w, cx| {
                if shell.designer.as_ref() != Some(view) {
                    return;
                }
                let designer = shell.designer.take().unwrap();
                designer.update(cx, |d, _| d.retire());
                shell
                    .dialogs
                    .close(cx, move |_| motion::dialog(designer.clone()));
                w.blur();
                if !matches!(event, designer::Closed::Cancelled) {
                    workspace.update(cx, |v, cx| v.refresh_catalog(cx));
                }
                if let designer::Closed::Created(text) = event {
                    use gpui_component::{WindowExt, notification::Notification};
                    if let Some(session) = shell.sessions.iter_mut().find(|s| s.view == workspace) {
                        session.branches.expand_schema(&schema);
                    }
                    w.push_notification(Notification::success(text.clone()), cx);
                }
                if let Some(i) = shell.sessions.iter().position(|s| s.view == workspace) {
                    shell.select(i, w, cx);
                }
                cx.notify();
            },
        )
        .detach();
        self.designer = Some(dialog);
        cx.notify();
    }

    fn manage(&mut self, start: connect::Start, w: &mut Window, cx: &mut Context<Self>) {
        if self.has_dialog() {
            return;
        }
        let previous = w.focused(cx);
        self.sessions[self.active]
            .view
            .update(cx, |v, cx| v.dismiss_completion(cx));
        let (choices, open) = match start {
            connect::Start::New => (vec![], Default::default()),
            connect::Start::Connections => {
                self.reload_saved(cx);
                (
                    self.saved.choices(),
                    self.sessions.iter().filter_map(|s| s.profile).collect(),
                )
            }
        };
        let dialog = cx.new(|cx| {
            Manager::new(
                choices,
                open,
                self.store.clone(),
                self.preferences.light,
                w,
                cx,
            )
        });
        cx.subscribe_in(&dialog, w, move |s, sender, event: &ManagerEvent, w, cx| {
            if s.manager.as_ref() != Some(sender) {
                return;
            }
            if let ManagerEvent::Remove(id) = event {
                s.remove_connection(*id, w, cx);
                return;
            }
            let manager = s.manager.take().unwrap();
            let p = Palette::new(s.preferences.light);
            s.dialogs
                .close(cx, move |_| Self::manager_panel(&manager, p));
            s.reload_saved(cx);
            if let ManagerEvent::Connected(name, view, profile) = event {
                s.add(name.clone(), view.clone(), *profile, w, cx);
            } else if let ManagerEvent::Activate(id) = event
                && let Some(i) = s.sessions.iter().position(|v| v.profile == Some(*id))
            {
                s.select(i, w, cx);
            } else if let Some(focus) = &previous {
                w.focus(focus);
            } else {
                w.blur();
            }
            cx.notify()
        })
        .detach();
        self.manager = Some(dialog);
        cx.notify()
    }

    fn manager_panel(manager: &Entity<Manager>, p: Palette) -> Div {
        motion::dialog(
            dialog_frame(p)
                .w(px(910.))
                .h(px(660.))
                .max_w_full()
                .max_h_full()
                .child(manager.clone()),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.preferences.light);
        let current = &self.sessions[self.active];
        let palette = current.view.read(cx).command_palette.clone();
        let mut workspace = AnyView::from(current.view.clone());
        // GPUI replays cached paint including its previous inherited opacity.
        if self.dialogs.settled() && self.has_dialog() {
            workspace = workspace.cached(StyleRefinement::default().size_full());
        }
        let body = col().relative().size_full().child(
            h_resizable("objects-split")
                .child(
                    resizable_panel()
                        .size(px(310.))
                        .size_range(px(205.)..px(760.))
                        .child(self.browser(cx)),
                )
                .child(
                    resizable_panel().size_range(px(550.)..px(10000.)).child(
                        div()
                            .size_full()
                            .id(current.view.entity_id().as_u64() as usize)
                            .child(workspace),
                    ),
                ),
        );
        let panel = if let Some(manager) = &self.manager {
            Some(Self::manager_panel(manager, p))
        } else if let Some(dialog) = &self.designer {
            Some(motion::dialog(dialog.clone()))
        } else if let Some(dialog) = &self.administration {
            Some(motion::dialog(dialog.clone()))
        } else {
            self.settings
                .as_ref()
                .map(|settings| settings.render(p, cx))
        };
        let body = col()
            .flex_1()
            .min_h_0()
            .child(self.dialogs.stack(body, panel, w, cx));
        // The palette draws its own scrim over the whole window. It must stay
        // nearly opaque: the app window can be translucent, and a light window
        // behind it would otherwise wash out the dim layer and the panel.
        let palette_overlay = palette.map(|view| {
            let panel = view.update(cx, |view, cx| view.panel(cx));
            let scrim = if self.preferences.light {
                rgba(0xe6edf7f5)
            } else {
                rgba(0x050a11ee)
            };
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(scrim)
                .child(panel)
        });
        col()
            .relative()
            .size_full()
            .font_family(gpui_component::Theme::global(cx).font_family.clone())
            .text_size(px(13.))
            .text_color(p.text)
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if s.designer.is_some() || s.administration.is_some() {
                    return;
                }
                if s.sessions
                    .get(s.active)
                    .is_some_and(|session| session.view.read(cx).command_palette.is_some())
                {
                    return;
                }
                if s.settings_key(e, w, cx) {
                    cx.stop_propagation();
                    return;
                }
                if e.keystroke.key == "escape"
                    && let Some(manager) = &s.manager
                {
                    cx.stop_propagation();
                    manager.update(cx, |m, cx| m.dismiss(cx));
                }
            }))
            .child(
                TitleBar::new()
                    .on_close_window(cx.listener(|s, _, w, cx| {
                        if s.should_close(w, cx) {
                            w.remove_window()
                        }
                    }))
                    .bg(dbhero_ui::toolbar_tint(p.bar, cx))
                    .border_color(p.line)
                    .child(row().child(app_icon()).child(bold("DB Hero")))
                    .child(div().truncate().child(current.name.clone())),
            )
            .child(body.children(gpui_component::Root::render_notification_layer(w, cx)))
            .children(palette_overlay)
    }
}
