//! List connections at startup. Only an explicit click may read credentials or open a database.
use super::*;
use gpui_component::tooltip::Tooltip;
use profiles::Profile;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

enum Status {
    Opening,
    Removing,
    Failed(String),
}

#[derive(Default)]
pub(super) struct SavedConnections {
    profiles: Vec<Profile>,
    pub(super) visible: Vec<usize>,
    pub(super) unreadable: bool,
    status: HashMap<Uuid, Status>,
}

impl SavedConnections {
    fn busy(&self, id: Uuid) -> bool {
        matches!(
            self.status.get(&id),
            Some(Status::Opening | Status::Removing)
        )
    }

    pub(super) fn choices(&self) -> Vec<Profile> {
        self.profiles
            .iter()
            .filter(|p| !self.busy(p.id))
            .cloned()
            .collect()
    }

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
        match self.store.list() {
            Ok(profiles) => {
                self.saved.unreadable = false;
                self.saved.profiles = profiles;
            }
            Err(e) => {
                tracing::warn!(error = %dbhero_engine::logging::kind(&e), "Could not read connections");
                self.saved.unreadable = true;
                cx.notify();
                return;
            }
        }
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
            Some(Status::Removing) => (
                tr::removing_connection(),
                p.muted,
                tr::removing_connection().to_owned(),
            ),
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
                    .debug_selector(move || format!("connection-edit-{index}"))
                    .h(h)
                    .px_1()
                    .tooltip(|w, cx| Tooltip::new(tr::edit_connection()).build(w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        if s.has_dialog() || s.saved.busy(id) {
                            return;
                        }
                        s.manage(connect::Start::Connections, w, cx);
                        if let Some(manager) = &s.manager {
                            manager.update(cx, |m, cx| m.select_profile(id, w, cx));
                        }
                    })),
            )
            .child(
                p.button("remove", "trash", "")
                    .debug_selector(move || format!("connection-remove-{index}"))
                    .h(h)
                    .px_1()
                    .tooltip(|w, cx| Tooltip::new(tr::remove_connection()).build(w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        if !s.has_dialog() {
                            s.remove_connection(id, w, cx);
                        }
                    })),
            )
            .into_any_element()
    }

    pub(super) fn remove_connection(&mut self, id: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        if self.saved.busy(id) {
            return;
        }
        let Some(profile) = self.saved.profiles.iter().find(|p| p.id == id) else {
            return;
        };
        let session = self
            .sessions
            .iter()
            .find(|s| s.profile == Some(id))
            .map(|s| s.view.entity_id());
        let mut message = tr::delete_notice().to_owned();
        if let Some(session) = session {
            let Some(detail) = self.disconnect_notice(session, tr::remove_open_notice(), w, cx)
            else {
                return;
            };
            message = format!("{message} {detail}");
        }
        let answer = w.prompt(
            PromptLevel::Warning,
            &tr::delete_question(&profile.name),
            Some(&message),
            &[tr::cancel(), tr::delete()],
            cx,
        );
        let store = self.store.clone();
        cx.spawn_in(w, async move |this, cx| {
            if !matches!(answer.await, Ok(1)) {
                return;
            }
            // End the confirmed session before letting the user start any more edits.
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    s.saved.status.insert(id, Status::Removing);
                    if let Some(manager) = &s.manager {
                        manager.update(cx, |m, cx| m.dismiss(cx));
                    }
                    if let Some(session) = session {
                        s.disconnect(session, w, cx);
                    }
                    cx.notify();
                })
            });
            let result = cx
                .background_executor()
                .spawn(async move { store.remove(id) })
                .await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    s.saved.status.remove(&id);
                    s.reload_saved(cx);
                    if let Err(e) = result {
                        let _reply = w.prompt(
                            PromptLevel::Warning,
                            tr::remove_failed(),
                            Some(&format!("{e:#}")),
                            &[tr::close()],
                            cx,
                        );
                    }
                })
            });
        })
        .detach();
    }

    fn open_saved(&mut self, id: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        if self.has_dialog()
            || self.saved.busy(id)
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
        let store = self.store.clone();
        let task = cx.background_executor().spawn(async move {
            let source = profile.prepare(&profile.read_secrets()?)?;
            let catalog = catalog::Prepared::open(&source, &dbhero_engine::Cancel::default())?;
            let history = history::History::load(&source, &store);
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
    use dbhero_core::i18n as tr;
    use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

    fn window<'a>(
        cx: &'a mut TestAppContext,
        store: &profiles::Store,
    ) -> (Entity<Shell>, &'a mut VisualTestContext) {
        let mut shell = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let view = cx.new(|cx| Shell::open(store.clone(), w, cx));
            shell = Some(view.clone());
            Root::new(view, w, cx)
        });
        cx.simulate_resize(size(px(1240.), px(800.)));
        cx.run_until_parked();
        (shell.unwrap(), cx)
    }

    fn click(id: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    fn answer(button: &str, cx: &mut VisualTestContext) {
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer(button);
        cx.run_until_parked();
    }

    fn fixture() -> (tempfile::TempDir, profiles::Store, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let store = profiles::Store::new(Some(dir.path().to_owned()));
        // Simulate an upgrade from an installation where connections were hidden.
        let settings = store.file("settings.json").unwrap();
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            settings,
            r#"{"show_saved_connections":false,"motion":false}"#,
        )
        .unwrap();
        let file = dir.path().join("orders.sqlite");
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute_batch(
                "CREATE TABLE orders(id INTEGER PRIMARY KEY); INSERT INTO orders VALUES (7);",
            )
            .unwrap();
        (dir, store, file)
    }

    #[gpui::test]
    fn connect_survives_restart_and_disconnect_until_removed(cx: &mut TestAppContext) {
        let (_home, store, file) = fixture();
        cx.update(crate::init_components);
        let id = {
            let (shell, ui) = window(cx, &store);
            click("new-connection", ui);
            click("driver-1", ui);
            click("connection-file", ui);
            ui.simulate_input(file.to_str().unwrap());
            ui.run_until_parked();
            click("connection-test", ui);
            assert!(store.list().unwrap().is_empty());
            assert!(shell.read_with(ui, |s, _| s.manager.is_some() && s.sessions.len() == 1));
            click("connection-connect", ui);
            let added = store.list().unwrap();
            assert_eq!(added.len(), 1);
            assert_eq!(added[0].name, "orders.sqlite");
            let id = added[0].id;
            shell.read_with(ui, |s, _| {
                assert!(s.manager.is_none());
                assert_eq!(s.sessions[s.active].profile, Some(id));
                assert!(s.saved.visible.is_empty());
            });
            ui.update(|w, _| w.remove_window());
            id
        };

        // Read a fresh shell from disk. Startup must not open the SQLite database.
        let (shell, ui) = window(cx, &store);
        shell.read_with(ui, |s, _| {
            assert_eq!(s.sessions.len(), 1);
            assert!(s.sessions[0].profile.is_none());
            assert_eq!(s.saved.visible, [0]);
            assert_eq!(s.saved.profiles[0].id, id);
            assert!(s.saved.status.is_empty());
        });
        click("saved-profile-0", ui);
        shell.read_with(ui, |s, _| {
            assert_eq!(s.sessions[s.active].profile, Some(id));
            assert!(s.saved.visible.is_empty());
        });
        assert_eq!(store.list().unwrap().len(), 1);
        ui.update(|w, cx| shell.update(cx, |s, cx| s.close(s.active, w, cx)));
        answer(tr::close(), ui);
        assert_eq!(store.list().unwrap()[0].id, id);
        click("connection-remove-0", ui);
        answer(tr::cancel(), ui);
        assert_eq!(store.list().unwrap()[0].id, id);
        assert_eq!(shell.read_with(ui, |s, _| s.sessions.len()), 1);
        click("connection-remove-0", ui);
        answer(tr::delete(), ui);
        assert!(store.list().unwrap().is_empty());
        assert!(shell.read_with(ui, |s, _| s.saved.visible.is_empty()));
        assert!(file.is_file());
        assert_eq!(
            rusqlite::Connection::open(&file)
                .unwrap()
                .query_row("SELECT id FROM orders", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            7
        );
        ui.update(|w, _| w.remove_window());
        let (shell, ui) = window(cx, &store);
        assert!(shell.read_with(ui, |s, _| s.saved.profiles.is_empty()));
    }

    #[gpui::test]
    fn editing_replaces_one_connection_and_opening_it_again_reuses_its_session(
        cx: &mut TestAppContext,
    ) {
        let (_home, store, file) = fixture();
        let original = Profile::new("Orders".into(), profiles::Settings::Sqlite { file });
        store.save(&original, Default::default(), None).unwrap();
        cx.update(crate::init_components);
        let (shell, ui) = window(cx, &store);

        click("connection-edit-0", ui);
        click("connection-name", ui);
        ui.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        });
        ui.simulate_input("Warehouse");
        ui.run_until_parked();
        click("connection-test", ui);
        assert_eq!(store.list().unwrap()[0].name, "Orders");
        click("connection-connect", ui);
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Warehouse");
        let id = entries[0].id;
        let view = shell.read_with(ui, |s, _| {
            assert_eq!(s.sessions[s.active].profile, Some(id));
            assert!(s.saved.visible.is_empty());
            s.sessions[s.active].view.clone()
        });

        ui.update(|w, cx| {
            shell.update(cx, |s, cx| {
                s.select(0, w, cx);
                s.manage(crate::connect::Start::Connections, w, cx);
            })
        });
        ui.run_until_parked();
        click("connection-profile-0", ui);
        shell.read_with(ui, |s, _| {
            assert!(s.manager.is_none());
            assert_eq!(s.sessions.len(), 2);
            assert_eq!(s.sessions[s.active].view, view);
        });
        let remove = |ui: &mut VisualTestContext| {
            ui.update(|w, cx| shell.update(cx, |s, cx| s.remove_connection(id, w, cx)));
        };
        remove(ui);
        answer(tr::cancel(), ui);
        assert_eq!(shell.read_with(ui, |s, _| s.sessions.len()), 2);
        remove(ui);
        answer(tr::delete(), ui);
        assert!(store.list().unwrap().is_empty());
        shell.read_with(ui, |s, _| {
            assert_eq!(s.sessions.len(), 1);
            assert!(s.saved.visible.is_empty());
        });
    }

    #[gpui::test]
    fn cancelling_removal_keeps_the_editor_and_confirming_refreshes_the_tree(
        cx: &mut TestAppContext,
    ) {
        let (_home, store, file) = fixture();
        let entry = Profile::new("Orders".into(), profiles::Settings::Sqlite { file });
        store.save(&entry, Default::default(), None).unwrap();
        cx.update(crate::init_components);
        let (shell, ui) = window(cx, &store);
        click("connection-edit-0", ui);
        click("connection-remove", ui);
        answer(tr::cancel(), ui);
        assert!(shell.read_with(ui, |s, _| s.manager.is_some()));
        assert_eq!(store.list().unwrap()[0].id, entry.id);
        click("connection-remove", ui);
        answer(tr::delete(), ui);
        assert!(store.list().unwrap().is_empty());
        shell.read_with(ui, |s, _| {
            assert!(s.manager.is_none());
            assert!(s.saved.visible.is_empty());
        });
    }

    #[gpui::test]
    fn unreadable_connection_list_can_be_retried_without_overwriting_it(cx: &mut TestAppContext) {
        let (_home, store, file) = fixture();
        let entry = Profile::new("Orders".into(), profiles::Settings::Sqlite { file });
        store.save(&entry, Default::default(), None).unwrap();
        let path = store.file("databases.json").unwrap();
        let good = std::fs::read(&path).unwrap();
        std::fs::write(&path, b"{bad").unwrap();
        cx.update(crate::init_components);
        let (shell, ui) = window(cx, &store);
        assert!(shell.read_with(ui, |s, _| s.saved.unreadable));
        assert_eq!(std::fs::read(&path).unwrap(), b"{bad");
        std::fs::write(&path, good).unwrap();
        click("retry-connections", ui);
        shell.read_with(ui, |s, _| {
            assert!(!s.saved.unreadable);
            assert_eq!(s.saved.visible, [0]);
            assert_eq!(s.saved.profiles[0].id, entry.id);
        });
    }

    #[gpui::test]
    fn cancel_demo_and_failed_connect_do_not_add_connections(cx: &mut TestAppContext) {
        let (_home, store, file) = fixture();
        cx.update(crate::init_components);
        let (shell, ui) = window(cx, &store);
        click("new-connection", ui);
        click("driver-1", ui);
        click("connection-file", ui);
        ui.simulate_input(file.with_extension("missing").to_str().unwrap());
        ui.run_until_parked();
        click("connection-connect", ui);
        assert!(shell.read_with(ui, |s, _| s.manager.is_some() && s.sessions.len() == 1));
        click("connection-cancel", ui);
        assert!(shell.read_with(ui, |s, _| s.manager.is_none()));
        click("new-connection", ui);
        click("driver-0", ui);
        click("connection-connect", ui);
        assert_eq!(shell.read_with(ui, |s, _| s.sessions.len()), 2);
        assert!(!store.file("databases.json").unwrap().exists());
    }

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
                let mut s = Shell::empty(Default::default(), Default::default(), false, w, cx);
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
