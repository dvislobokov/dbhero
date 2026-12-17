use super::*;
use crate::i18n as tr;
mod settings;
mod tree;
use connect::Manager;
use tree::{Branches, Tree};

pub struct OpenConnections;
impl EventEmitter<OpenConnections> for Workspace {}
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
    Connected(String, Entity<Workspace>),
}
impl EventEmitter<ManagerEvent> for Manager {}

struct Session {
    name: String,
    view: Entity<Workspace>,
    branches: Branches,
    _subscriptions: [Subscription; 2],
}

pub struct Shell {
    sessions: Vec<Session>,
    active: usize,
    manager: Option<Entity<Manager>>,
    preferences: settings::Preferences,
    settings: Option<settings::Dialog>,
    settings_unreadable: bool,
    tree: Tree,
}

impl Shell {
    pub fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let loaded = settings::Preferences::load();
        let settings_unreadable = loaded.is_err();
        if settings_unreadable {
            tracing::warn!("Could not read settings.json");
        }
        let preferences = loaded.unwrap_or_default();
        preferences.apply(cx);
        let mut shell = Self {
            sessions: vec![],
            active: 0,
            manager: None,
            preferences,
            settings: None,
            settings_unreadable,
            tree: Tree::new(w, cx),
        };
        shell.demo(w, cx);
        shell
    }
    fn demo(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let tables = Source::Demo.catalog().expect("Схема демобазы");
        let history = history::History::load(&Source::Demo);
        let view = cx
            .new(|cx| Workspace::new(Source::Demo, tables, history, self.preferences.light, w, cx));
        self.add(Source::Demo.label(), view, w, cx)
    }
    fn add(
        &mut self,
        name: String,
        view: Entity<Workspace>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription =
            cx.subscribe_in(&view, w, |s, _, _: &OpenConnections, w, cx| s.manage(w, cx));
        let changed = cx.subscribe(&view, |s, view, _: &catalog::Changed, cx| {
            if let Some(session) = s.sessions.iter_mut().find(|it| it.view == view) {
                session.branches.sync(view.read(cx));
                s.reindex(cx);
            }
        });
        let branches = Branches::new(view.read(cx));
        self.sessions.push(Session {
            name,
            view,
            branches,
            _subscriptions: [subscription, changed],
        });
        self.select(self.sessions.len() - 1, w, cx);
        if !self.tree.find.read(cx).value().is_empty() {
            self.tree.find.update(cx, |v, cx| v.set_value("", w, cx));
        }
        self.reindex(cx);
        self.tree
            .scroll
            .scroll_to_item_strict(self.tree.rows.root(self.active), ScrollStrategy::Top);
    }
    fn select(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        w.set_window_title(&format!("{} — DB Hero", self.sessions[index].name));
        self.sessions[index]
            .view
            .update(cx, |v, cx| v.activate(v.active, w, cx));
        cx.notify()
    }
    pub fn should_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut saved = true;
        for session in &self.sessions {
            saved &= session.view.update(cx, |v, cx| v.flush_tabs(cx));
        }
        let busy = self
            .sessions
            .iter()
            .any(|session| session.view.read(cx).docs.iter().any(|d| d.busy));
        if saved && !busy {
            return true;
        }
        let answer = w.prompt(
            PromptLevel::Warning,
            tr::exit_question(),
            Some(if !saved {
                tr::unsaved_tabs()
            } else {
                tr::busy_exit()
            }),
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
    fn close(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.sessions[index].view.entity_id();
        let saved = self.sessions[index]
            .view
            .update(cx, |v, cx| v.flush_tabs(cx));
        let message = if !saved {
            tr::disconnect_unsaved()
        } else {
            tr::disconnect_notice()
        };
        let reply = w.prompt(
            PromptLevel::Warning,
            &tr::disconnect_question(&self.sessions[index].name),
            Some(message),
            &[tr::cancel(), tr::close()],
            cx,
        );
        cx.spawn_in(w, async move |this, cx| {
            if matches!(reply.await, Ok(1)) {
                let _ = cx.update(|w, cx| {
                    this.update(cx, |s, cx| {
                        if let Some(i) = s.sessions.iter().position(|v| v.view.entity_id() == id) {
                            s.sessions.remove(i);
                            s.reindex(cx);
                            if s.sessions.is_empty() {
                                s.demo(w, cx);
                            } else {
                                let next = if i < s.active {
                                    s.active - 1
                                } else {
                                    s.active.min(s.sessions.len() - 1)
                                };
                                s.select(next, w, cx);
                            }
                        }
                    })
                });
            }
        })
        .detach()
    }
    fn manage(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.manager.is_some() {
            return;
        }
        w.blur();
        let dialog = cx.new(|cx| Manager::new(self.preferences.light, w, cx));
        cx.subscribe_in(&dialog, w, |s, _, event: &ManagerEvent, w, cx| {
            s.manager = None;
            w.blur();
            if let ManagerEvent::Connected(name, view) = event {
                s.add(name.clone(), view.clone(), w, cx);
            }
            cx.notify()
        })
        .detach();
        self.manager = Some(dialog);
        cx.notify()
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.preferences.light);
        let current = &self.sessions[self.active];
        let mut body = col().relative().flex_1().child(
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
                            .child(current.view.clone()),
                    ),
                ),
        );
        if let Some(manager) = &self.manager {
            body = body.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x00000066))
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_3()
                    .child(
                        div()
                            .w(px(910.))
                            .h(px(660.))
                            .max_w_full()
                            .max_h_full()
                            .border_1()
                            .border_color(p.line)
                            .rounded(px(8.))
                            .overflow_hidden()
                            .child(manager.clone()),
                    ),
            );
        }
        if let Some(dialog) = &self.settings {
            body = body.child(dialog.render(p, cx));
        }
        col()
            .size_full()
            .font_family("Segoe UI")
            .text_size(px(13.))
            .text_color(p.text)
            .bg(p.bg)
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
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
                    .bg(p.bar)
                    .border_color(p.line)
                    .child(row().child(app_icon()).child(bold("DB Hero")))
                    .child(div().truncate().child(current.name.clone())),
            )
            .child(body)
    }
}
