//! Prefix search reads one page per open database. A new search never opens
//! a connection to a sibling database or changes the expanded tree.
use super::*;
use db::search::{Hit as Match, Kind};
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
            Kind::Routine(kind) => (
                "code",
                format!("{} · {}", hit.schema, kind.label()),
                kind.label(),
            ),
        };
        let mut hint = format!("{} · {}\n{}", hit.name, kind, path);
        if !hit.detail.is_empty() {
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

    pub(super) fn open_first_hit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let first = std::iter::once(self.active)
            .chain(0..self.sessions.len())
            .find(|&s| self.sessions[s].view.read(cx).catalog.hit(0).is_some());
        if let Some(s) = first {
            self.open_hit(s, 0, w, cx);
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
            if let Some(object) = hit.object() {
                v.show_object_definition(object, hit.schema, w, cx);
            } else if let Some(i) = hit.table_index(&v.tables) {
                if matches!(hit.kind, Kind::Column(_)) {
                    v.open_table(i, Some(Page::Structure), w, cx);
                    v.doc_mut().focus_member(Some((db::COL, hit.name)));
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
