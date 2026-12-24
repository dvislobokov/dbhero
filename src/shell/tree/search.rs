//! Prefix search reads one page per open database. A new search never opens
//! a connection to a sibling database or changes the expanded tree.
use super::*;
use dbhero_editor::{DefinitionHost, RedisHost};
use dbhero_engine::search::{Hit as Match, Kind};

use std::time::Duration;

impl Rows {
    pub(super) fn search(&mut self, root: usize, sessions: &[Session], cx: &App) {
        self.push(root, Root, 1);
        let id = sessions[root].view.entity_id();
        for (i, session) in sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.belongs_to(id))
        {
            let v = session.view.read(cx);
            if v.source.remote() {
                self.push(i, Database, 1);
            }
            if v.catalog.refresh_error.is_some() {
                self.push(i, Error, 1);
            }
            self.push(i, SearchStatus, 1);
            if let Some(Ok(page)) = v.catalog.lookup.as_ref().and_then(|q| q.result.as_ref()) {
                self.push(i, Hit(0), page.hits.len());
            }
        }
    }
}

impl Shell {
    pub(in crate::shell) fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.tree.delay = None;
        self.tree.pending = None;
        self.tree.enter_waiting = false;
        for session in &self.sessions {
            session.view.update(cx, |v, _| v.clear_lookup());
        }
        self.reindex(cx);
        self.tree
            .scroll
            .scroll_to_item_strict(0, ScrollStrategy::Top);
        if !self.tree.searching() {
            return;
        }
        let query = self.tree.query.clone();
        self.tree.delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.tree.searching() && s.tree.query == query {
                    for i in 0..s.sessions.len() {
                        s.search_attached(i, cx);
                    }
                }
            });
        }));
    }

    pub(super) fn start_prefix_search(&mut self, cx: &mut Context<Self>) {
        self.tree.delay = None;
        for i in 0..self.sessions.len() {
            self.search_attached(i, cx);
        }
    }

    pub(in crate::shell) fn search_attached(&self, index: usize, cx: &mut Context<Self>) {
        let session = &self.sessions[index];
        if self.tree.searching() && session.view.read(cx).catalog.lookup.is_none() {
            session
                .view
                .update(cx, |v, cx| v.find_objects(self.tree.query.clone(), 0, cx));
        }
    }

    pub(super) fn search_mode_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let p = Palette::new(self.preferences.light);
        let (icon, hint) = if self.tree.prefix_mode {
            ("database", tr::catalog_prefix_hint())
        } else {
            ("filter", tr::catalog_local_hint())
        };
        p.button("search-mode", "", "")
            .px_1()
            .child(glyph(icon).text_color(if self.tree.prefix_mode {
                p.blue
            } else {
                p.muted
            }))
            .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
            .on_click(cx.listener(|s, _, w, cx| {
                s.tree.prefix_mode = !s.tree.prefix_mode;
                let placeholder = s.tree.placeholder();
                s.tree.find.update(cx, |v, cx| {
                    v.set_placeholder(placeholder, w, cx);
                    v.focus(w, cx);
                });
                s.search_changed(cx);
            }))
    }

    pub(super) fn search_status(&self, s: usize, h: Pixels, cx: &Context<Self>) -> AnyElement {
        let p = Palette::new(self.preferences.light);
        let view = &self.sessions[s].view;
        let v = view.read(cx);
        let button = |icon: &'static str, label: &'static str, page| {
            let view = view.downgrade();
            p.button(icon, icon, label)
                .px_1()
                .h(h)
                .on_click(cx.listener(move |shell, _, _, cx| {
                    if shell.tree.searching() {
                        let _ = view.update(cx, |v, cx| {
                            v.find_objects(shell.tree.query.clone(), page, cx)
                        });
                    }
                }))
        };
        let row = row()
            .id(("search-status", s))
            .gap_1()
            .h(h)
            .pl(px(if v.source.remote() { 36. } else { 24. }))
            .pr_1()
            .text_xs()
            .text_color(p.muted);
        match v.catalog.lookup.as_ref().and_then(|q| q.result.as_ref()) {
            None => row.child(tr::catalog_searching()),
            Some(Err(message)) => {
                let hint = message.clone();
                row.child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(p.bad)
                        .child(message.clone()),
                )
                .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                .child(button(
                    "refresh",
                    tr::retry(),
                    v.catalog.lookup.as_ref().map_or(0, |q| q.page),
                ))
            }
            Some(Ok(page)) => {
                let start = page.page * PAGE_SIZE;
                let summary = if page.hits.is_empty() {
                    tr::catalog_no_matches().to_owned()
                } else {
                    format!("{}–{}", start + 1, start + page.hits.len())
                };
                row.child(summary)
                    .child(div().flex_1())
                    .when(page.page > 0, |d| {
                        d.child(button("left", "", page.page - 1))
                    })
                    .when(page.more, |d| d.child(button("right", "", page.page + 1)))
                    .child(button("refresh", "", page.page))
            }
        }
        .into_any_element()
    }

    pub(super) fn search_hit_line(
        &self,
        s: usize,
        index: usize,
        h: Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        let view = &self.sessions[s].view;
        let v = view.read(cx);
        let Some(hit) = v.catalog.hit(index) else {
            return div().h(h).into_any_element();
        };
        let p = Palette::new(self.preferences.light);
        let (icon, path, kind) = match &hit.kind {
            Kind::Column(table) => (
                "columns",
                format!("{}.{}", hit.schema, table),
                tr::columns(),
            ),
            Kind::Table => ("grid", hit.schema.clone(), tr::tables()),
            Kind::View => ("panel", hit.schema.clone(), tr::views()),
            Kind::RedisKey => ("key", hit.detail.clone(), tr::keys()),
            Kind::Routine(kind) => (
                "code",
                format!("{} · {}", hit.schema, kind.label()),
                kind.label(),
            ),
        };
        let mut hint = format!("{} · {}\n{}", hit.name, kind, path);
        if !hit.detail.is_empty() && path != hit.detail {
            hint.push_str(&format!("\n{}", hit.detail));
        }
        let menu = self.tree_menu(s, Hit(index), None, cx);
        div()
            .id(SharedString::from(format!(
                "match-{:?}-{index}",
                view.entity_id()
            )))
            .h(h)
            .child(
                row()
                    .id("object")
                    .h(h)
                    .pl(px(if v.source.remote() { 36. } else { 24. }))
                    .pr_2()
                    .gap_1()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .child(glyph(icon).text_color(p.blue))
                    .child(div().flex_1().min_w_0().truncate().child(hit.name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .max_w(relative(0.48))
                            .truncate()
                            .child(path),
                    )
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                    .on_click(cx.listener(move |shell, _, w, cx| shell.open_hit(s, index, w, cx)))
                    .context_menu(menu),
            )
            .into_any_element()
    }

    pub(in crate::shell) fn open_first_hit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.tree.enter_waiting = false;
        if !self.tree.searching() || !self.tree.find.focus_handle(cx).is_focused(w) {
            return;
        }
        // Prefer the active database even if another server replied faster.
        let active = self.active;
        for s in std::iter::once(active).chain((0..self.sessions.len()).filter(|&i| i != active)) {
            let result = self.sessions[s]
                .view
                .read(cx)
                .catalog
                .lookup
                .as_ref()
                .and_then(|q| q.result.as_ref());
            match result {
                Some(Ok(page)) if !page.hits.is_empty() => return self.open_hit(s, 0, w, cx),
                None => {
                    self.tree.enter_waiting = true;
                    return;
                }
                _ => {}
            }
        }
    }

    pub(super) fn open_hit(
        &mut self,
        s: usize,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hit) = self
            .sessions
            .get(s)
            .and_then(|session| session.view.read(cx).catalog.hit(index))
            .cloned()
        else {
            return;
        };
        self.tree.pending = None;
        self.tree.enter_waiting = false;
        self.select(s, w, cx);
        if self.active == s {
            self.reveal_hit(hit, true, w, cx);
        }
    }

    // Newly created objects can be returned by the server before the next
    // refresh. Resolve by name once more after refresh, never by a stale index.
    fn reveal_hit(&mut self, hit: Match, refresh: bool, w: &mut Window, cx: &mut Context<Self>) {
        let view = &self.sessions[self.active].view;
        view.update(cx, |v, cx| {
            if matches!(hit.kind, Kind::RedisKey) {
                v.open_redis_key(&hit.name, &hit.detail, w, cx);
            } else if let Some(object) = hit.object() {
                v.show_object_definition(object, hit.schema, w, cx);
            } else if let Some(i) = hit.table_index(&v.tables) {
                if matches!(hit.kind, Kind::Column(_)) {
                    v.open_table(i, Some(Page::Structure), w, cx);
                    v.doc_mut()
                        .focus_member(Some((dbhero_engine::COL, hit.name)));
                } else {
                    v.open_table(i, None, w, cx);
                }
            } else if refresh {
                self.tree.pending = Some((view.entity_id(), hit));
                v.refresh_catalog(cx);
            } else {
                v.catalog.refresh_error = Some(tr::match_missing(&hit.name));
                cx.emit(catalog::Changed(None));
            }
        });
    }

    pub(in crate::shell) fn resume_hit(
        &mut self,
        view: &Entity<Workspace>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .tree
            .pending
            .as_ref()
            .is_some_and(|(id, _)| *id == view.entity_id())
            && let Some((_, hit)) = self.tree.pending.take()
            && self.sessions[self.active].view == *view
            && view.read(cx).catalog.refresh_error.is_none()
        {
            self.reveal_hit(hit, false, w, cx);
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{Duration, Hit, Page, Shell, Workspace, catalog};
    use crate::{Content, Root};
    use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};

    fn shell(
        cx: &mut TestAppContext,
    ) -> (Entity<Shell>, Entity<Workspace>, &mut VisualTestContext) {
        let source = dbhero_engine::Source::demo();
        let data = source.catalog().unwrap();
        shell_with_catalog(cx, source, data)
    }

    fn shell_with_catalog(
        cx: &mut TestAppContext,
        source: dbhero_engine::Source,
        data: dbhero_engine::Catalog,
    ) -> (Entity<Shell>, Entity<Workspace>, &mut VisualTestContext) {
        cx.update(crate::init_components);
        let mut fixture = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let catalog = catalog::Prepared::new(&source, data);
            let view =
                cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
            let shell = cx.new(|cx| {
                let mut s = Shell::empty(Default::default(), Default::default(), false, w, cx);
                s.add("Demo".into(), view.clone(), None, w, cx);
                s
            });
            fixture = Some((shell.clone(), view));
            Root::new(shell, w, cx)
        });
        let (shell, view) = fixture.unwrap();
        cx.run_until_parked();
        (shell, view, cx)
    }
    #[gpui::test]
    fn redis_keys_expand_and_collapse_without_a_schema_or_an_open_console_session(
        cx: &mut TestAppContext,
    ) {
        use super::super::{Category, Node, Scope};
        use dbhero_engine::server::{Options, Tls};

        let options = Options {
            host: "127.0.0.1".into(),
            port: 1,
            database: "3".into(),
            tls: Tls::Disable,
            ca: None,
            connect_timeout: 1,
            statement_timeout: 1000,
            windows_auth: false,
            shared_memory: false,
        };
        let source = dbhero_engine::drivers::Engine::Redis
            .prepare(&options, "", "")
            .unwrap();
        let data = dbhero_engine::Catalog {
            schemas: vec!["3".into()],
            namespace: dbhero_engine::Namespace::fixed("3".into(), "3".into()),
            siblings: vec!["4".into()],
            ..Default::default()
        };
        let (shell, view, cx) = shell_with_catalog(cx, source, data);
        let branch = (Scope::Schema(0), Category::RedisKeys);
        let group = Node::Extra(branch);
        let nodes = |s: &Shell| {
            let rows = &s.tree.rows;
            (0..rows.len).map(|i| rows.at(i).1).collect::<Vec<_>>()
        };
        let closed = [Node::Root, Node::Database, group, Node::Sibling(0)];

        cx.update(|w, cx| {
            view.update(cx, |v, _| {
                let mut entries = dbhero_engine::catalog::Entries::default();
                entries
                    .items
                    .push(("cart:42".into(), "hash · 7 · TTL 30 s".into()));
                v.catalog.groups.insert(branch, Ok(entries));
            });
            shell.update(cx, |s, cx| {
                assert_eq!(nodes(s), closed);
                s.toggle(0, group, w, cx);
                assert_eq!(
                    nodes(s),
                    [
                        Node::Root,
                        Node::Database,
                        group,
                        Node::Entry(branch, 0),
                        Node::Sibling(0)
                    ]
                );
            });
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            shell.update(cx, |s, cx| {
                s.toggle(0, group, w, cx);
                assert_eq!(nodes(s), closed);
            });
            let Content::Sql(console) = &view.read(cx).doc().content else {
                panic!("expected the Redis console");
            };
            assert!(console.session.status().is_none());
        });
    }

    fn type_prefix(shell: &Entity<Shell>, text: &str, cx: &mut VisualTestContext) {
        cx.update(|w, cx| {
            shell.read(cx).tree.find.clone().update(cx, |field, cx| {
                field.focus(w, cx);
                field.set_value(text.to_owned(), w, cx);
            });
        });
        cx.run_until_parked();
    }
    fn settle(cx: &mut VisualTestContext) {
        cx.background_executor
            .advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn enter_during_debounce_submits_once_and_keeps_the_search_text(cx: &mut TestAppContext) {
        let (shell, view, cx) = shell(cx);
        type_prefix(&shell, "changed_", cx);
        assert!(view.read_with(cx, |v, _| v.catalog.lookup.is_none()));
        cx.simulate_keystrokes("enter");
        settle(cx);
        shell.read_with(cx, |s, cx| {
            assert!(!s.tree.enter_waiting);
            assert_eq!(s.tree.find.read(cx).value().as_ref(), "changed_");
            let v = view.read(cx);
            assert_eq!(
                v.doc().member_focus,
                Some((dbhero_engine::COL, "changed_at".to_owned()))
            );
            assert_eq!(v.docs.len(), 2);
        });
    }

    #[gpui::test]
    fn collapsing_cancels_passive_sibling_reads_only(cx: &mut TestAppContext) {
        use super::{Intent, Opening};
        let (shell, view, cx) = shell(cx);
        let passive = dbhero_engine::Cancel::default();
        let explicit = dbhero_engine::Cancel::default();
        let id = view.entity_id();
        cx.update(|_, cx| {
            shell.update(cx, |s, cx| {
                s.sessions[0].opening.insert(
                    "a".into(),
                    Opening::Loading(Intent::Expand, id, passive.clone()),
                );
                s.sessions[0].opening.insert(
                    "b".into(),
                    Opening::Loading(Intent::Console, id, explicit.clone()),
                );
                s.set_connection_open(0, false, cx);
                assert!(passive.requested());
                assert!(!explicit.requested());
                assert!(!s.sessions[0].opening.contains_key("a"));
                s.sessions[0].opening.clear();
                assert!(explicit.requested());
            })
        });
    }

    #[gpui::test]
    fn fast_typing_and_enter_open_an_unexpanded_column(cx: &mut TestAppContext) {
        let (shell, view, cx) = shell(cx);
        type_prefix(&shell, "cit", cx);
        cx.background_executor
            .advance_clock(Duration::from_millis(100));
        type_prefix(&shell, "customer_i", cx);
        cx.background_executor
            .advance_clock(Duration::from_millis(150));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.catalog.lookup.is_none()));
        settle(cx);
        view.read_with(cx, |v, _| {
            assert_eq!(v.catalog.hit(0).unwrap().name, "customer_id");
            assert_eq!(v.catalog.hit(0).unwrap().table(), Some("audit"));
            assert_eq!(v.catalog.hit(1).unwrap().table(), Some("orders"));
            assert!(v.catalog.hit(2).is_none());
        });
        shell.read_with(cx, |s, _| {
            assert_eq!(s.tree.rows.len, 4);
            assert_eq!(s.tree.rows.at(2), (0, Hit(0)));
            assert_eq!(s.tree.rows.at(3), (0, Hit(1)));
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            let Content::Table {
                index,
                page: Page::Structure,
                ..
            } = v.doc().content
            else {
                panic!("expected a table structure")
            };
            assert_eq!(v.tables[index].name, "audit");
            assert!(v.tables[index].loaded);
            assert_eq!(
                v.doc().member_focus,
                Some((dbhero_engine::COL, "customer_id".into()))
            );
        });
        type_prefix(&shell, "", cx);
        settle(cx);
        assert!(view.read_with(cx, |v, _| v.catalog.lookup.is_none()));
        assert!(shell.read_with(cx, |s, _| {
            s.sessions[0]
                .branches
                .groups
                .iter()
                .any(|(_, g)| *g == dbhero_engine::COL)
        }));
    }

    #[gpui::test]
    fn refresh_after_external_ddl_remaps_existing_and_new_objects(cx: &mut TestAppContext) {
        let (shell, view, cx) = shell(cx);
        let source = view.read_with(cx, |v, _| v.source.clone());
        dbhero_engine::console::Session::default()
            .execute(
                &source,
                &"CREATE TABLE aaa_new(unloaded_key INTEGER);".into(),
                &dbhero_engine::Cancel::default(),
            )
            .unwrap();
        type_prefix(&shell, "unloaded", cx);
        settle(cx);
        assert!(view.read_with(cx, |v, _| {
            v.catalog.hit(0).unwrap().table_index(&v.tables).is_none()
        }));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        shell.read_with(cx, |s, cx| {
            let v = view.read(cx);
            assert_eq!(v.catalog.revision, 1);
            let index = v.doc().table_index().unwrap();
            assert_eq!(v.tables[index].name, "aaa_new");
            let customers = v.tables.iter().position(|t| t.name == "customers").unwrap();
            assert!(
                s.sessions[0]
                    .branches
                    .groups
                    .contains(&(customers, dbhero_engine::COL))
            );
            assert!(v.tables[customers].loaded);
            assert!(s.tree.pending.is_none());
        });
    }
}
