use super::*;

/// A background expansion may be upgraded to an explicit activation while loading.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Intent {
    Expand,
    Activate,
    Console,
    Diagram,
}
pub(super) enum Opening {
    Loading(Intent, EntityId, dbhero_engine::Cancel),
    Failed(String),
}

// Disconnecting the parent or discarding a collapsed expansion releases its
// slot. A late reply must not consume a newer slot with the same database name.
impl Drop for Opening {
    fn drop(&mut self) {
        if let Self::Loading(_, _, cancel) = self {
            cancel.request();
        }
    }
}

impl Session {
    pub(super) fn cancel_expansions(&mut self) {
        self.opening
            .retain(|_, opening| !matches!(opening, Opening::Loading(Intent::Expand, _, _)));
    }

    pub(super) fn belongs_to(&self, root: EntityId) -> bool {
        self.view.entity_id() == root || self.parent == Some(root)
    }
}

impl Shell {
    pub(super) fn open_database(
        &mut self,
        owner: usize,
        index: usize,
        intent: Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.sessions[self.active].view.entity_id();
        let session = &mut self.sessions[owner];
        let id = session.view.entity_id();
        let workspace = session.view.read(cx);
        let Some(name) = workspace.catalog.siblings.get(index).cloned() else {
            return;
        };
        if let Some(Opening::Loading(previous, from, _)) = session.opening.get_mut(&name) {
            if intent != Intent::Expand {
                *previous = intent;
                *from = active;
            }
            return;
        }
        let cancel = dbhero_engine::Cancel::default();
        session.opening.insert(
            name.clone(),
            Opening::Loading(intent, active, cancel.clone()),
        );
        let source = workspace.source.clone();
        let database = name.clone();
        let worker = cancel.clone();
        let store = self.store.clone();
        let task = cx.background_executor().spawn(async move {
            worker.check()?;
            let source = source.in_database(&database)?;
            let catalog = catalog::Prepared::open(&source, &worker)?;
            worker.check()?;
            let history = history::History::load(&source, &store);
            Ok::<_, anyhow::Error>((source, catalog, history))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |shell, cx| {
                    let Some(root) = shell.sessions.iter_mut().find(|s| s.view.entity_id() == id)
                    else {
                        return;
                    };
                    if cancel.requested() {
                        return;
                    }
                    let Some(Opening::Loading(intent, from, _)) = root.opening.remove(&name) else {
                        return;
                    };
                    match result {
                        Ok((source, catalog, history)) => {
                            let label = format!("{} · {name}", root.name);
                            let focus = w.focused(cx);
                            let view = cx.new(|cx| {
                                Workspace::new(
                                    source,
                                    catalog,
                                    history,
                                    shell.preferences.light,
                                    w,
                                    cx,
                                )
                            });
                            let i = shell.attach(label, view, Some(id), w, cx);
                            if intent == Intent::Console {
                                shell.sessions[i]
                                    .view
                                    .update(cx, |v, cx| v.new_console(w, cx));
                            } else if intent == Intent::Diagram {
                                shell.sessions[i].view.update(cx, |v, cx| {
                                    v.open_diagram(dbhero_engine::diagram::Scope::Database, w, cx)
                                });
                            }
                            if intent != Intent::Expand
                                && shell.sessions[shell.active].view.entity_id() == from
                                && shell.manager.is_none()
                                && shell.settings.is_none()
                            {
                                shell.select(i, w, cx);
                            } else if let Some(handle) = focus {
                                w.focus(&handle);
                            }
                        }
                        Err(e) => {
                            root.opening.insert(
                                name,
                                Opening::Failed(format!("{} · {e:#}", tr::database_load_error())),
                            );
                        }
                    }
                    shell.reindex(cx);
                })
            });
        })
        .detach();
        self.reindex(cx);
    }
}
