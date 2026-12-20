//! Saved profiles are shortcuts. Only an explicit click may read credentials or open a database.
use super::*;
use gpui_component::tooltip::Tooltip;
use profiles::Profile;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

enum Status {
    Opening,
    Failed(String),
}

#[derive(Default)]
pub(super) struct SavedConnections {
    profiles: Vec<Profile>,
    pub(super) visible: Vec<usize>,
    status: HashMap<Uuid, Status>,
}

impl SavedConnections {
    pub(super) fn index(&mut self, sessions: &[Session], query: &str) {
        self.visible.clear();
        if self.profiles.is_empty() {
            return;
        }
        let open: HashSet<_> = sessions.iter().filter_map(|s| s.profile).collect();
        for (i, profile) in self.profiles.iter().enumerate() {
            if !open.contains(&profile.id)
                && (query.is_empty() || profile.name.to_lowercase().contains(query))
            {
                self.visible.push(i);
            }
        }
    }
}

impl Shell {
    pub(super) fn reload_saved(&mut self, cx: &mut Context<Self>) {
        self.saved.profiles = if self.preferences.show_saved_connections {
            profiles::list().unwrap_or_else(|e| {
                tracing::warn!(error = %dbhero_engine::logging::kind(&e), "Could not read saved connections");
                Vec::new()
            })
        } else {
            Vec::new()
        };
        self.saved
            .status
            .retain(|id, _| self.saved.profiles.iter().any(|p| p.id == *id));
        self.reindex(cx);
    }

    pub(super) fn saved_line(&self, index: usize, h: Pixels, cx: &Context<Self>) -> AnyElement {
        let p = Palette::new(self.preferences.light);
        let profile = &self.saved.profiles[self.saved.visible[index]];
        let id = profile.id;
        let (action, color, hint) = match self.saved.status.get(&id) {
            Some(Status::Opening) => (tr::loading(), p.muted, tr::loading().to_owned()),
            Some(Status::Failed(error)) => (tr::retry(), p.bad, error.clone()),
            None => (
                tr::connect(),
                p.muted,
                format!("{} · {}", profile.name, tr::connect()),
            ),
        };
        row()
            .id(SharedString::from(format!("saved-{id}")))
            .debug_selector(move || format!("saved-profile-{index}"))
            .w_full()
            .h(h)
            .gap_1()
            .pr_1()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |d| d.bg(p.hover))
            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            .on_click(cx.listener(move |s, _, w, cx| s.open_saved(id, w, cx)))
            .child(
                div()
                    .w(px(18.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(glyph("right").text_color(color)),
            )
            .child(logo(profile.driver(), 18.))
            .child(
                div()
                    .ml_1()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(profile.name.clone()),
            )
            .child(div().flex_none().text_xs().text_color(color).child(action))
            .child(
                p.button("edit", "pencil", "")
                    .h(h)
                    .px_1()
                    .tooltip(|w, cx| Tooltip::new(tr::edit_connection()).build(w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        if s.has_dialog() {
                            return;
                        }
                        s.manage(connect::Start::Saved, w, cx);
                        if let Some(manager) = &s.manager {
                            manager.update(cx, |m, cx| m.select_profile(id, w, cx));
                        }
                    })),
            )
            .into_any_element()
    }

    fn open_saved(&mut self, id: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        if self.has_dialog()
            || matches!(self.saved.status.get(&id), Some(Status::Opening))
            || self.sessions.iter().any(|s| s.profile == Some(id))
        {
            return;
        }
        let Some(profile) = self.saved.profiles.iter().find(|p| p.id == id).cloned() else {
            return;
        };
        self.saved.status.insert(id, Status::Opening);
        cx.notify();
        let from = self.sessions[self.active].view.entity_id();
        let task = cx.background_executor().spawn(async move {
            let source = profile.prepare(&profile.read_secrets()?)?;
            let catalog = catalog::Prepared::open(&source, &dbhero_engine::Cancel::default())?;
            let history = history::History::load(&source);
            Ok::<_, anyhow::Error>((profile.name, source, catalog, history))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    // The profile may have been deleted, replaced or opened from the dialog.
                    if !matches!(s.saved.status.remove(&id), Some(Status::Opening))
                        || s.sessions.iter().any(|v| v.profile == Some(id))
                    {
                        return;
                    }
                    match result {
                        Err(e) => {
                            tracing::warn!(error = %dbhero_engine::logging::kind(&e), "Could not open saved connection");
                            s.saved.status.insert(id, Status::Failed(format!("{e:#}")));
                            cx.notify();
                        }
                        Ok((name, source, catalog, history)) => {
                            let view = cx.new(|cx| {
                                Workspace::new(source, catalog, history, s.preferences.light, w, cx)
                            });
                            if !s.has_dialog() && s.sessions[s.active].view.entity_id() == from {
                                s.add(name, view, Some(id), w, cx);
                            } else {
                                let i = s.attach(name, view, None, w, cx);
                                s.sessions[i].profile = Some(id);
                                s.reindex(cx);
                            }
                        }
                    }
                })
            });
        })
        .detach();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{Profile, Root, Shell, Source, Status, Workspace, catalog, profiles};
    use gpui::{AppContext, Modifiers, TestAppContext, px, size};

    #[gpui::test]
    fn saved_rows_are_lazy_and_a_failed_open_leaves_the_workspace_intact(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let profile = |name: &str| {
            Profile::new(
                name.into(),
                profiles::Settings::Sqlite {
                    file: dir.path().join("missing.sqlite"),
                },
            )
        };
        let first = profile("Orders");
        let id = first.id;
        cx.update(crate::init_components);
        let mut fixture = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let source = Source::demo();
            let catalog = catalog::Prepared::new(&source, source.catalog().unwrap());
            let view =
                cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
            let shell = cx.new(|cx| {
                let mut s = Shell::empty(Default::default(), false, w, cx);
                s.saved.profiles = vec![first, profile("Orders"), profile("Audit")];
                s.add("Demo".into(), view.clone(), None, w, cx);
                s.set_connection_open(0, false, cx);
                s
            });
            fixture = Some((shell.clone(), view));
            Root::new(shell, w, cx)
        });
        cx.simulate_resize(size(px(1240.), px(800.)));
        cx.run_until_parked();
        let (shell, view) = fixture.unwrap();
        shell.read_with(cx, |s, _| {
            assert_eq!(s.saved.visible, [0, 1, 2]);
            assert!(s.saved.status.is_empty());
        });
        let bounds = cx.debug_bounds("saved-profile-0").unwrap();
        assert_eq!(
            bounds.size.width,
            cx.debug_bounds("saved-profile-2").unwrap().size.width
        );
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|_, cx| {
            shell.update(cx, |s, cx| {
                assert!(matches!(s.saved.status.get(&id), Some(Status::Failed(_))));
                assert_eq!(s.sessions.len(), 1);
                assert_eq!(s.sessions[s.active].view, view);
                assert!(!dir.path().join("missing.sqlite").exists());
                // Same display name, different profile IDs. Hiding one must keep the other.
                s.sessions[0].profile = Some(id);
                s.tree.query = "order".into();
                s.reindex(cx);
                assert_eq!(s.saved.visible, [1]);
                s.sessions[0].profile = None;
                s.reindex(cx);
                assert_eq!(s.saved.visible, [0, 1]);
            })
        });
    }
}
