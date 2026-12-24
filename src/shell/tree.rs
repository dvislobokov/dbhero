use super::{
    Session, Shell,
    databases::{Intent, Opening},
};
use crate::{Page, Workspace, browser, catalog};
use catalog::{Branch, Request, Scope};
use dbhero_core::i18n as tr;
use dbhero_engine::catalog::{Category, PAGE_SIZE};
use dbhero_ui::*;
use gpui::{prelude::*, *};
use gpui_component::{
    Sizable,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use std::{
    collections::{BTreeSet, HashSet},
    ops::Range,
};
mod menu;
mod search;

fn flat_schema(v: &Workspace) -> bool {
    v.source.dialect().flat_schema()
}
fn scope_level(scope: Scope, v: &Workspace) -> usize {
    match scope {
        Scope::Server => 2,
        Scope::Database => 3,
        Scope::Schema(_) => 2 + usize::from(v.source.remote() && !flat_schema(v)),
    }
}

#[derive(Default)]
pub(super) struct Branches {
    root: bool,
    database: bool,
    database_objects: bool,
    server_objects: bool,
    virtual_views: bool,
    schemas: HashSet<String>,
    folded: HashSet<usize>,
    tables: BTreeSet<usize>,
    groups: HashSet<(usize, &'static str)>,
    extra: HashSet<Branch>,
}
impl Branches {
    pub(super) fn expand_schema(&mut self, schema: &str) {
        self.root = true;
        self.database = true;
        self.schemas.insert(schema.to_owned());
    }

    pub(super) fn new(view: &Workspace) -> Self {
        let mut b = Self {
            root: true,
            database: true,
            ..Default::default()
        };
        if let Some(i) = view.current {
            b.schemas.insert(view.tables[i].schema.clone());
            b.tables.insert(i);
            b.groups.insert((i, dbhero_engine::COL));
        } else if let Some((schema, _)) = view.catalog.schemas.first() {
            b.schemas.insert(schema.clone());
        }
        b
    }
    pub(super) fn expanded_scopes(&self, v: &Workspace) -> Vec<Scope> {
        let mut scopes: Vec<_> = v
            .catalog
            .schemas
            .iter()
            .enumerate()
            .filter(|(_, s)| self.schemas.contains(&s.0))
            .map(|(i, _)| Scope::Schema(i))
            .collect();
        if self.database_objects {
            scopes.push(Scope::Database)
        }
        if self.server_objects {
            scopes.push(Scope::Server)
        }
        scopes
    }
    pub(super) fn sync(&mut self, map: &catalog::Remap, catalog: &catalog::State) {
        let schemas: HashSet<_> = catalog.schemas.iter().map(|(s, _)| s.as_str()).collect();
        self.schemas.retain(|s| schemas.contains(s.as_str()));
        self.folded = self
            .folded
            .iter()
            .filter_map(|i| map.folders.get(i).copied())
            .collect();
        self.tables = self
            .tables
            .iter()
            .filter_map(|&i| map.tables.get(i).copied().flatten())
            .collect();
        self.groups = self
            .groups
            .iter()
            .filter_map(|&(i, title)| Some(((*map.tables.get(i)?)?, title)))
            .collect();
        self.extra = self
            .extra
            .iter()
            .filter_map(|&key| map.branch(key))
            .collect();
    }

    fn visible(&self, request: Request, v: &Workspace) -> bool {
        let scope_open = |scope| {
            self.root
                && match scope {
                    Scope::Server => self.server_objects,
                    Scope::Database => self.database && self.database_objects,
                    Scope::Schema(i) => {
                        self.database
                            && (flat_schema(v)
                                || v.catalog
                                    .schemas
                                    .get(i)
                                    .is_some_and(|(s, _)| self.schemas.contains(s)))
                    }
                }
        };
        match request {
            Request::Refresh | Request::Search => true,
            Request::Count(scope) => scope_open(scope),
            Request::Group(k, _) => scope_open(k.0) && self.extra.contains(&k),
            Request::Table(i) => {
                let schema = v.catalog.schemas.partition_point(|(_, r)| r.end <= i);
                self.tables.contains(&i)
                    && scope_open(Scope::Schema(schema))
                    && v.catalog.folders.get(schema).is_some_and(|folders| {
                        folders
                            .iter()
                            .any(|f| f.contains(&i) && !self.folded.contains(&f.start))
                    })
            }
        }
    }

    pub(super) fn restore(&self, v: &mut Workspace, cx: &mut Context<Workspace>) {
        if !self.root {
            return;
        }
        let tables = self
            .tables
            .iter()
            .copied()
            .filter(|&i| self.visible(Request::Table(i), v))
            .collect();
        let groups = self
            .extra
            .iter()
            .copied()
            .filter(|&k| self.visible(Request::Group(k, 0), v))
            .collect();
        v.restore_details(tables, groups, cx);
        if v.source.pg() {
            for scope in self.expanded_scopes(v) {
                if self.visible(Request::Count(scope), v) {
                    v.load_counts(scope, cx);
                }
            }
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.root
    }
    pub(super) fn set_root(&mut self, open: bool) {
        self.root = open;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Root,
    Database,
    Sibling(usize),
    DatabaseObjects,
    ServerObjects,
    VirtualViews,
    Sessions,
    Error,
    Schema(usize),
    Folder(usize, usize),
    Table(usize),
    Status(usize),
    Group(usize, usize),
    Member(usize, usize, usize),
    Extra(Branch),
    Pager(Branch),
    Entry(Branch, usize),
    SearchStatus,
    Hit(usize),
}
impl Node {
    fn member(&self, table: &dbhero_engine::Table) -> Option<(&'static str, String)> {
        let Member(_, g, n) = *self else { return None };
        let group = table.groups.get(g)?;
        Some((group.title, group.items.get(n)?.0.clone()))
    }
}
use Node::*;

// Consecutive siblings occupy one run, even for a schema with thousands of tables.
// Only the viewport is converted to GPUI elements.
struct Run {
    start: usize,
    session: usize,
    first: Node,
}
#[derive(Default)]
pub(super) struct Rows {
    runs: Vec<Run>,
    len: usize,
}
impl Rows {
    fn push(&mut self, session: usize, first: Node, count: usize) {
        if count > 0 {
            self.runs.push(Run {
                start: self.len,
                session,
                first,
            });
            self.len += count;
        }
    }
    pub(super) fn root(&self, s: usize) -> usize {
        self.runs
            .iter()
            .find(|r| r.session == s && r.first == Root)
            .map_or(0, |r| r.start)
    }
    fn at(&self, index: usize) -> (usize, Node) {
        let r = &self.runs[self.runs.partition_point(|r| r.start <= index) - 1];
        let offset = index - r.start;
        (
            r.session,
            match r.first {
                Sibling(i) => Sibling(i + offset),
                Table(i) => Table(i + offset),
                Member(i, g, n) => Member(i, g, n + offset),
                Entry(k, n) => Entry(k, n + offset),
                Hit(n) => Hit(n + offset),
                node => node,
            },
        )
    }
    fn details(
        &mut self,
        s: usize,
        tables: &[dbhero_engine::Table],
        b: &Branches,
        i: usize,
        search: bool,
    ) {
        let t = &tables[i];
        if !t.loaded {
            if !search {
                self.push(s, Status(i), 1);
            }
            return;
        }
        for (g, group) in t.groups.iter().enumerate() {
            self.push(s, Group(i, g), 1);
            if search || b.groups.contains(&(i, group.title)) {
                self.push(s, Member(i, g, 0), group.items.len());
            }
        }
    }
    fn folder(
        &mut self,
        s: usize,
        tables: &[dbhero_engine::Table],
        b: &Branches,
        range: Range<usize>,
        filter: Option<&str>,
    ) {
        let first = range.start;
        let mut next = first;
        if let Some(q) = filter {
            let mut found = false;
            for i in range.clone() {
                let t = &tables[i];
                let member = t
                    .groups
                    .iter()
                    .any(|g| g.items.iter().any(|(n, _)| n.to_lowercase().contains(q)));
                if !member && !t.name.to_lowercase().contains(q) {
                    continue;
                }
                if !found {
                    self.push(s, Folder(first, range.len()), 1);
                    found = true;
                }
                self.push(s, Table(i), 1);
                if member || b.tables.contains(&i) {
                    self.details(s, tables, b, i, true);
                }
            }
            return;
        }
        self.push(s, Folder(first, range.len()), 1);
        if b.folded.contains(&first) {
            return;
        }
        for &i in b.tables.range(range.clone()) {
            self.push(s, Table(next), i + 1 - next);
            self.details(s, tables, b, i, false);
            next = i + 1;
        }
        self.push(s, Table(next), range.end - next);
    }
    fn append(&mut self, s: usize, sessions: &[Session], q: &str, cx: &App) {
        let session = &sessions[s];
        let v = session.view.read(cx);
        let b = &session.branches;
        self.push(s, Root, 1);
        if !b.root && q.is_empty() {
            return;
        }
        let filter = if session.name.to_lowercase().contains(q) {
            ""
        } else {
            q
        };
        self.database(s, session, filter, cx);
        if !v.source.remote() {
            return;
        }

        // Maintain server order when an unopened database becomes a workspace.
        let mut children = sessions
            .iter()
            .enumerate()
            .filter(|(_, child)| child.parent == Some(session.view.entity_id()))
            .map(|(i, child)| (child.view.read(cx).source.label(), i))
            .collect::<std::collections::BTreeMap<_, _>>();
        if children.is_empty() && filter.is_empty() {
            self.push(s, Sibling(0), v.catalog.siblings.len());
        } else {
            for (i, name) in v.catalog.siblings.iter().enumerate() {
                if let Some(index) = children.remove(name) {
                    self.database(index, &sessions[index], filter, cx);
                } else if filter.is_empty() || name.to_lowercase().contains(filter) {
                    self.sibling(s, i);
                }
            }
        }
        // Never lose a workspace if a later privilege change hides its name.
        for index in children.into_values() {
            self.database(index, &sessions[index], filter, cx);
        }
        if v.source.pg() {
            self.section(s, session, Scope::Server, filter, cx);
        }
    }

    fn sibling(&mut self, s: usize, index: usize) {
        if let Some(Run {
            start,
            session,
            first: Sibling(first),
        }) = self.runs.last()
            && *session == s
            && first + (self.len - start) == index
        {
            self.len += 1;
        } else {
            self.push(s, Sibling(index), 1);
        }
    }

    fn database(&mut self, s: usize, session: &Session, q: &str, cx: &App) {
        let v = session.view.read(cx);
        let b = &session.branches;
        let filter = if v.source.label().to_lowercase().contains(q) {
            ""
        } else {
            q
        };
        let remote = v.source.remote();
        let start = self.runs.len();
        if remote {
            self.push(s, Database, 1);
        }
        if v.catalog.refresh_error.is_some() {
            self.push(s, Error, 1);
        }
        if remote && !b.database && q.is_empty() {
            return;
        }
        let kinds = dbhero_engine::catalog::kinds(v.source.dialect());
        let flat = flat_schema(v);
        for (i, (schema, _)) in v.catalog.schemas.iter().enumerate() {
            if !flat {
                self.push(s, Schema(i), 1);
                if !b.schemas.contains(schema) && q.is_empty() {
                    continue;
                }
            }
            let before = self.runs.len();
            let query =
                (!filter.is_empty() && !schema.to_lowercase().contains(filter)).then_some(filter);
            for range in &v.catalog.folders[i] {
                self.folder(s, &v.tables, b, range.clone(), query);
            }
            self.extras(s, session, Scope::Schema(i), kinds, query, cx);
            if !flat && query.is_some() && self.runs.len() == before {
                self.pop_header();
            }
        }
        if v.source.pg() {
            self.section(s, session, Scope::Database, filter, cx);
            let all = filter.is_empty() || tr::virtual_views().to_lowercase().contains(filter);
            if v.catalog
                .monitoring
                .has(dbhero_engine::stats::Report::Sessions)
                && (all || tr::sessions().to_lowercase().contains(filter))
            {
                self.push(s, VirtualViews, 1);
                if b.virtual_views || !q.is_empty() {
                    self.push(s, Sessions, 1);
                }
            }
        }
        if remote && !filter.is_empty() && self.runs.len() == start + 1 {
            self.pop_header();
        }
    }

    fn pop_header(&mut self) {
        self.runs.pop();
        self.len -= 1;
    }

    fn section(&mut self, s: usize, session: &Session, scope: Scope, q: &str, cx: &App) {
        let (node, label, open) = match scope {
            Scope::Database => (
                DatabaseObjects,
                tr::database_objects(),
                session.branches.database_objects,
            ),
            Scope::Server => (
                ServerObjects,
                tr::server_objects(),
                session.branches.server_objects,
            ),
            Scope::Schema(_) => unreachable!(),
        };
        self.push(s, node, 1);
        let before = self.runs.len();
        let query = (!q.is_empty() && !label.to_lowercase().contains(q)).then_some(q);
        if open || !q.is_empty() {
            self.extras(s, session, scope, scope.pg_categories(), query, cx);
            if query.is_some() && self.runs.len() == before {
                self.pop_header();
            }
        }
    }
    fn extras(
        &mut self,
        s: usize,
        session: &Session,
        scope: Scope,
        kinds: &[Category],
        filter: Option<&str>,
        cx: &App,
    ) {
        let v = session.view.read(cx);
        let b = &session.branches;
        for &kind in kinds {
            let k = (scope, kind);
            let page = v.catalog.groups.get(&k);
            if page.is_none() && v.catalog.counts.get(&scope).and_then(|c| c.get(&kind)) == Some(&0)
            {
                continue;
            }
            let entries = page.and_then(|r| r.as_ref().ok());
            let matches = filter.is_none_or(|q| kind.label().to_lowercase().contains(q));
            let q = filter.unwrap_or_default();
            if !matches
                && !entries
                    .is_some_and(|p| p.items.iter().any(|(n, _)| n.to_lowercase().contains(q)))
            {
                continue;
            }
            self.push(s, Extra(k), 1);
            if b.extra.contains(&k) || (filter.is_some() && page.is_some()) {
                if entries.is_none_or(|p| p.more || p.page > 0 || p.items.is_empty()) {
                    self.push(s, Pager(k), 1);
                }
                if let Some(p) = entries {
                    if matches {
                        self.push(s, Entry(k, 0), p.items.len());
                    } else {
                        for (n, (name, _)) in p.items.iter().enumerate() {
                            if name.to_lowercase().contains(q) {
                                self.push(s, Entry(k, n), 1);
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(super) struct Tree {
    pub(super) find: Entity<InputState>,
    pub(super) rows: Rows,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) query: String,
    prefix_mode: bool,
    delay: Option<Task<()>>,
    pub(super) enter_waiting: bool,
    pending: Option<(EntityId, dbhero_engine::search::Hit)>,
}
impl Tree {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Shell>) -> Self {
        let find = cx.new(|cx| InputState::new(w, cx).placeholder(tr::catalog_prefix()));
        cx.subscribe(&find, |s, find, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                s.tree.query = find.read(cx).value().trim().to_lowercase();
                s.search_changed(cx);
            } else if matches!(event, InputEvent::Blur) {
                s.tree.enter_waiting = false;
            }
        })
        .detach();
        Self {
            find,
            rows: Rows::default(),
            scroll: UniformListScrollHandle::new(),
            query: String::new(),
            prefix_mode: true,
            delay: None,
            enter_waiting: false,
            pending: None,
        }
    }

    fn searching(&self) -> bool {
        self.prefix_mode && !self.query.is_empty()
    }

    pub(super) fn placeholder(&self) -> &'static str {
        if self.prefix_mode {
            tr::catalog_prefix()
        } else {
            tr::catalog_local()
        }
    }
}

impl Shell {
    pub(super) fn reindex(&mut self, cx: &mut Context<Self>) {
        let mut rows = Rows::default();
        for (i, s) in self.sessions.iter().enumerate() {
            if s.parent.is_none() {
                if self.tree.searching() {
                    rows.search(i, &self.sessions, cx);
                } else {
                    rows.append(i, &self.sessions, &self.tree.query, cx);
                }
            }
        }
        self.saved.index(&self.sessions, &self.tree.query);
        self.tree.rows = rows;
        cx.notify();
    }
    pub(super) fn browser(&self, cx: &mut Context<Self>) -> Div {
        use gpui_component::scroll::ScrollableElement;
        let p = Palette::new(self.preferences.light);
        let list = uniform_list(
            "objects",
            self.tree.rows.len + self.saved.visible.len(),
            cx.processor(|s, range: Range<usize>, _, cx| {
                range.map(|i| s.line(i, cx)).collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(self.tree.scroll.clone());
        col()
            .size_full()
            .bg(panel_tint(p.panel, cx))
            .border_r_1()
            .border_color(p.line)
            .child(
                p.strip()
                    .bg(gpui::transparent_black())
                    .gap_1()
                    .child(bold(tr::objects()).min_w_0().truncate())
                    .child(div().flex_1())
                    .child(
                        p.button("new-connection", "plus", tr::connection())
                            .px_1()
                            .debug_selector(|| "new-connection".into())
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.manage(crate::connect::Start::New, w, cx)
                            })),
                    )
                    .child(
                        p.button(
                            "theme",
                            if self.preferences.light {
                                "moon"
                            } else {
                                "sun"
                            },
                            "",
                        )
                        .px_1()
                        .on_click(cx.listener(|s, _, w, cx| s.toggle_theme(w, cx))),
                    )
                    .child(
                        p.button("settings", "settings", "")
                            .px_1()
                            .tooltip(|w, cx| Tooltip::new(tr::settings()).build(w, cx))
                            .on_click(cx.listener(|s, _, w, cx| s.open_settings(w, cx))),
                    ),
            )
            .child(
                row()
                    .px_2()
                    .py_2()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .capture_action(cx.listener(
                                |s, _: &gpui_component::input::Enter, w, cx| {
                                    w.prevent_default();
                                    cx.stop_propagation();
                                    if s.tree.searching() {
                                        s.start_prefix_search(cx);
                                        s.open_first_hit(w, cx);
                                    }
                                },
                            ))
                            .child(
                                Input::new(&self.tree.find)
                                    .small()
                                    .prefix(glyph("search"))
                                    .cleanable(true),
                            ),
                    )
                    .child(self.search_mode_button(cx))
                    .child(
                        p.button("collapse-connections", "collapse", "")
                            .px_1()
                            .tooltip(|w, cx| Tooltip::new(tr::collapse_all()).build(w, cx))
                            .on_click(cx.listener(|s, _, w, cx| {
                                for session in &mut s.sessions {
                                    session.branches.root = false;
                                    session.cancel_expansions();
                                    session
                                        .view
                                        .update(cx, |v, _| v.cancel_hidden(|_, _| false));
                                }
                                if !s.tree.find.read(cx).value().is_empty() {
                                    s.tree.query.clear();
                                    s.tree.find.update(cx, |v, cx| v.set_value("", w, cx));
                                    s.search_changed(cx);
                                }
                                s.reindex(cx);
                                s.tree.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
                            })),
                    ),
            )
            .when(self.saved.unreadable, |d| {
                d.child(
                    row()
                        .px_2()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(p.bad)
                                .child(tr::read_profiles()),
                        )
                        .child(
                            p.button("retry-connections", "", tr::retry())
                                .debug_selector(|| "retry-connections".into())
                                .on_click(cx.listener(|s, _, _, cx| s.reload_saved(cx))),
                        ),
                )
            })
            .child(
                div()
                    .id("object-scroll")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px_1()
                    .child(list)
                    .vertical_scrollbar(&self.tree.scroll),
            )
    }
    fn line(&self, row_id: usize, cx: &mut Context<Self>) -> AnyElement {
        let h = px(if self.sessions[self.active].view.read(cx).compact {
            24.
        } else {
            28.
        });
        if row_id >= self.tree.rows.len {
            return self.saved_line(row_id - self.tree.rows.len, h, cx);
        }
        let (s, node) = self.tree.rows.at(row_id);
        let session = &self.sessions[s];
        let b = &session.branches;
        let v = session.view.read(cx);
        let p = Palette::new(self.preferences.light);
        let active = s == self.active;
        let searching = !self.tree.query.is_empty();
        let sublevel = usize::from(v.source.remote() && !flat_schema(v));
        let mut info = String::new();
        let mut color = p.muted;
        let (level, open, icon, title) = match node {
            SearchStatus => return self.search_status(s, h, cx),
            Hit(i) => return self.search_hit_line(s, i, h, cx),
            Root => {
                let name = v.source.label();
                if v.catalog.refreshing() {
                    info = tr::refreshing().into();
                } else if v.source.remote() {
                    info = (v.catalog.siblings.len() + 1).to_string();
                } else if name != session.name {
                    info = name;
                }
                (0, Some(b.root || searching), "", session.name.clone())
            }
            Database => {
                info = if v.catalog.refreshing() {
                    tr::refreshing().to_owned()
                } else if flat_schema(v) {
                    v.tables.len().to_string()
                } else {
                    v.catalog.schemas.len().to_string()
                };
                (
                    1,
                    Some(b.database || searching),
                    "database",
                    v.source.label(),
                )
            }
            Sibling(i) => {
                let name = &v.catalog.siblings[i];
                info = match session.opening.get(name) {
                    Some(Opening::Loading(..)) => tr::loading().to_owned(),
                    Some(Opening::Failed(e)) => {
                        color = p.bad;
                        e.clone()
                    }
                    None => "…".into(),
                };
                (1, Some(false), "database", name.clone())
            }
            DatabaseObjects => (
                2,
                Some(b.database_objects || searching),
                "db",
                tr::database_objects().into(),
            ),
            ServerObjects => (
                1,
                Some(b.server_objects || searching),
                "server",
                tr::server_objects().into(),
            ),
            VirtualViews => {
                info = "1".into();
                (
                    2,
                    Some(b.virtual_views || searching),
                    "folder",
                    tr::virtual_views().into(),
                )
            }
            Sessions => (3, None, "sessions", tr::sessions().into()),
            Error => {
                color = p.bad;
                (
                    1,
                    None,
                    "refresh",
                    v.catalog.refresh_error.clone().unwrap_or_default(),
                )
            }
            Schema(i) => {
                let name = &v.catalog.schemas[i].0;
                (
                    1 + sublevel,
                    Some(b.schemas.contains(name) || searching),
                    "schema",
                    name.clone(),
                )
            }
            Folder(i, len) => {
                info = len.to_string();
                (
                    2 + sublevel,
                    Some(!b.folded.contains(&i) || searching),
                    "folder",
                    dbhero_engine::label(v.tables[i].relation).to_owned(),
                )
            }
            Table(i) => {
                let t = &v.tables[i];
                (
                    3 + sublevel,
                    Some(b.tables.contains(&i) || searching && t.loaded),
                    if t.view { "panel" } else { "grid" },
                    t.name.clone(),
                )
            }
            Status(i) => {
                let label = if let Some(e) = v.catalog.errors.get(&i) {
                    color = p.bad;
                    tr::retry_error(e)
                } else if !v.catalog.loading_table(i) {
                    tr::load_structure().into()
                } else {
                    tr::loading_structure().into()
                };
                (4 + sublevel, None, "refresh", label)
            }
            Group(i, g) => {
                let group = &v.tables[i].groups[g];
                info = group.items.len().to_string();
                (
                    4 + sublevel,
                    Some(b.groups.contains(&(i, group.title)) || searching),
                    browser::symbol(group.title),
                    dbhero_engine::label(group.title).into(),
                )
            }
            Member(i, g, n) => {
                let group = &v.tables[i].groups[g];
                let (name, detail) = &group.items[n];
                if matches!(group.title, dbhero_engine::COL | dbhero_engine::FK) {
                    info = detail.clone();
                }
                let icon = if group.title == dbhero_engine::COL {
                    if detail.ends_with("· PK") {
                        "key"
                    } else {
                        "doc"
                    }
                } else {
                    browser::symbol(group.title)
                };
                (5 + sublevel, None, icon, name.clone())
            }
            Extra(k) => {
                if let Some(count) = v.catalog.counts.get(&k.0).and_then(|c| c.get(&k.1)) {
                    info = count.to_string();
                } else if let Some(Ok(page)) = v.catalog.groups.get(&k)
                    && !page.more
                {
                    info = (page.page * PAGE_SIZE + page.items.len()).to_string()
                }
                let icon = match k.1 {
                    Category::Functions
                    | Category::Procedures
                    | Category::Aggregates
                    | Category::WindowFunctions => "code",
                    Category::Types | Category::Domains | Category::Storage => "types",
                    Category::Sequences => "hash",
                    Category::RedisKeys => "key",
                    _ => "folder",
                };
                (
                    scope_level(k.0, v),
                    Some(b.extra.contains(&k) || searching && v.catalog.groups.contains_key(&k)),
                    icon,
                    k.1.label().into(),
                )
            }
            Pager(k) => return self.pager(row_id, s, k, h, cx),
            Entry(k, n) => {
                let Some(Ok(page)) = v.catalog.groups.get(&k) else {
                    return div().h(h).into_any_element();
                };
                let (name, detail) = &page.items[n];
                info = k.1.detail(detail);
                let icon = if k.1 == Category::RedisKeys {
                    "key"
                } else {
                    "doc"
                };
                (scope_level(k.0, v) + 1, None, icon, name.clone())
            }
        };
        let selected = active && matches!(node,Table(i) if v.current==Some(i));
        let root = node == Root;
        let active_root = self.sessions[self.active].belongs_to(session.view.entity_id());
        let mut line = row()
            .id("line")
            .gap_1()
            .h(h)
            .pl(px(12. * level as f32))
            .pr_2()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |d| d.bg(p.hover))
            .when(selected, |d| d.bg(p.selected))
            .when(root, |d| {
                d.font_weight(FontWeight::SEMIBOLD).when(active_root, |d| {
                    d.when(!p.light, |d| d.bg(p.selected)).text_color(p.blue)
                })
            })
            .when(active && node == Database, |d| {
                d.text_color(p.blue).font_weight(FontWeight::SEMIBOLD)
            })
            .when(color == p.bad, |d| d.text_color(p.bad))
            .on_click(cx.listener(move |shell, e: &ClickEvent, w, cx| {
                shell.click(s, node, e.click_count() >= 2, w, cx)
            }));
        if self.tree.searching() {
            line = line.child(div().w(px(12.)).flex_none());
        } else if let Some(expanded) = open {
            line = line.child(
                p.button("expand", if expanded { "down" } else { "right" }, "")
                    .w(px(18.))
                    .h(h)
                    .px_0()
                    .on_click(cx.listener(move |shell, _, w, cx| {
                        cx.stop_propagation();
                        shell.toggle(s, node, w, cx);
                    })),
            );
        } else {
            line = line.child(div().w(px(12.)).flex_none());
        }
        if root {
            line = line.child(logo(v.source.driver(), 18.));
        } else if !icon.is_empty() {
            let tint = match node {
                Sessions | VirtualViews => rgb(if self.preferences.light {
                    0x7e40be
                } else {
                    0xc096ed
                }),
                Database | Sibling(_) | Folder(..) | Extra(_) => p.blue,
                _ if open == Some(true) => p.blue,
                _ => color,
            };
            line = line.child(glyph(icon).text_color(tint));
        }
        if matches!(node, Entry(..) | Status(..) | Error) || title.len() > 26 || info.len() > 18 {
            let hint = if info.is_empty() {
                title.clone()
            } else {
                format!("{title} · {info}")
            };
            line = line.tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx));
        }
        line = line.child(div().ml_1().min_w_0().flex_1().truncate().child(title));
        if !info.is_empty() {
            line = line.child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .max_w(relative(0.42))
                    .truncate()
                    .child(info),
            );
        }
        let menu = self.tree_menu(s, node, open, cx);
        div()
            .id(SharedString::from(format!(
                "tree-{:?}-{}-{node:?}",
                session.view.entity_id(),
                v.catalog.revision
            )))
            .h(h)
            .child(line.context_menu(menu))
            .into_any_element()
    }
    fn pager(
        &self,
        id: usize,
        s: usize,
        key: Branch,
        h: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.preferences.light);
        let view = &self.sessions[s].view;
        let button = |icon, label: &'static str, target| {
            let view = view.clone();
            p.button(icon, icon, label)
                .px_1()
                .h(h)
                .on_click(cx.listener(move |_, _, _, cx| {
                    view.update(cx, |v, cx| v.load_group(key, target, cx));
                }))
        };
        let line = row()
            .id(id)
            .h(h)
            .pl(px(12. * (1 + scope_level(key.0, view.read(cx))) as f32))
            .gap_1()
            .text_xs()
            .text_color(p.muted);
        match view.read(cx).catalog.groups.get(&key) {
            Some(Ok(entries)) => {
                let start = entries.page * PAGE_SIZE;
                line.child(if entries.items.is_empty() {
                    tr::no_objects().into()
                } else {
                    format!("{}–{}", start + 1, start + entries.items.len())
                })
                .child(div().flex_1())
                .when(entries.page > 0, |d| {
                    d.child(button("left", "", entries.page - 1))
                })
                .when(entries.more, |d| {
                    d.child(button("right", "", entries.page + 1))
                })
                .child(button("refresh", "", entries.page))
            }
            Some(Err(e)) => line
                .child(div().flex_1().truncate().text_color(p.bad).child(e.clone()))
                .child(button("refresh", tr::retry(), 0)),
            None if view.read(cx).catalog.loading_group(key) => line.child(tr::loading()),
            None => line.child(button("refresh", tr::load_structure(), 0)),
        }
        .into_any_element()
    }

    pub(super) fn set_connection_open(&mut self, s: usize, open: bool, cx: &mut Context<Self>) {
        let owner = self.sessions[s].view.entity_id();
        for session in self
            .sessions
            .iter_mut()
            .filter(|session| session.belongs_to(owner))
        {
            if !open {
                session.cancel_expansions();
            }
            let b = &mut session.branches;
            b.set_root(open);
            session.view.update(cx, |v, cx| {
                if open {
                    b.restore(v, cx);
                } else {
                    v.cancel_hidden(|_, _| false);
                }
            });
        }
        self.reindex(cx);
    }

    fn toggle(&mut self, s: usize, node: Node, w: &mut Window, cx: &mut Context<Self>) {
        if let Sibling(i) = node {
            return self.open_database(s, i, Intent::Expand, w, cx);
        }
        if node == Root {
            return self.set_connection_open(s, !self.sessions[s].branches.root, cx);
        }
        let session = &mut self.sessions[s];
        let b = &mut session.branches;
        session.view.update(cx, |v, cx| match node {
            Database => b.database = !b.database,
            DatabaseObjects => {
                b.database_objects = !b.database_objects;
                if b.database_objects {
                    v.load_counts(Scope::Database, cx)
                }
            }
            ServerObjects => {
                b.server_objects = !b.server_objects;
                if b.server_objects {
                    v.load_counts(Scope::Server, cx)
                }
            }
            VirtualViews => b.virtual_views = !b.virtual_views,
            Schema(i) => {
                let name = &v.catalog.schemas[i].0;
                if !b.schemas.remove(name) {
                    b.schemas.insert(name.clone());
                    v.load_counts(Scope::Schema(i), cx);
                }
            }
            Folder(i, _) => {
                if !b.folded.remove(&i) {
                    b.folded.insert(i);
                }
            }
            Table(i) => {
                if !b.tables.remove(&i) {
                    b.tables.insert(i);
                    v.load_table(i, cx);
                }
            }
            Group(i, g) => {
                let key = (i, v.tables[i].groups[g].title);
                if !b.groups.remove(&key) {
                    b.groups.insert(key);
                }
            }
            Extra(k) if !b.extra.remove(&k) => {
                b.extra.insert(k);
                v.reveal_group(k, cx);
            }
            _ => {}
        });
        session.view.update(cx, |v, cx| {
            v.cancel_hidden(|request, view| b.visible(request, view));
            if matches!(
                node,
                Database | Schema(_) | Folder(..) | DatabaseObjects | ServerObjects
            ) {
                b.restore(v, cx);
            }
        });
        self.reindex(cx);
    }
    fn show_sessions(&mut self, s: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.select(s, w, cx);
        self.sessions[s].view.update(cx, |v, cx| {
            v.open_monitor(Some(dbhero_engine::stats::Report::Sessions), w, cx)
        });
    }
    fn click(
        &mut self,
        s: usize,
        node: Node,
        double: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tree.searching() && matches!(node, Root | Database) {
            self.select(s, w, cx);
            return;
        }
        match node {
            Root => {
                let owner = self.sessions[s].view.entity_id();
                if self.sessions[self.active].belongs_to(owner) {
                    self.toggle(s, node, w, cx);
                } else {
                    self.select(s, w, cx);
                    self.set_connection_open(s, true, cx);
                }
            }
            Database => {
                if s == self.active {
                    self.toggle(s, node, w, cx)
                } else {
                    self.select(s, w, cx);
                    if !self.sessions[s].branches.database {
                        self.toggle(s, Database, w, cx);
                    }
                }
            }
            Sibling(i) => self.open_database(s, i, Intent::Activate, w, cx),
            Sessions => {
                if double {
                    self.show_sessions(s, w, cx)
                }
            }
            Schema(_) | Folder(..) | Extra(_) | DatabaseObjects | ServerObjects | VirtualViews => {
                self.toggle(s, node, w, cx)
            }
            Table(i) | Group(i, _) | Member(i, ..) => {
                if self.active != s {
                    self.select(s, w, cx);
                }
                self.sessions[s].view.update(cx, |v, cx| {
                    if !matches!(node, Table(_)) {
                        v.open_table(i, Some(Page::Structure), w, cx);
                        let focus = node.member(&v.tables[i]);
                        v.doc_mut().focus_member(focus);
                    } else if double {
                        v.open_table(i, None, w, cx);
                    } else {
                        v.current = Some(i);
                        w.focus(&v.tree_focus);
                        cx.notify();
                    }
                });
                cx.notify()
            }
            Status(i) => self.sessions[s]
                .view
                .update(cx, |v, cx| v.load_table(i, cx)),
            Error => self.sessions[s]
                .view
                .update(cx, |v, cx| v.refresh_catalog(cx)),
            Entry(k, n) => {
                if double {
                    self.select(s, w, cx);
                    self.sessions[s]
                        .view
                        .update(cx, |v, cx| v.show_catalog_entry(k, n, w, cx));
                }
            }
            Pager(_) | Hit(_) | SearchStatus => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Branches, Node::*, Rows};
    #[test]
    fn refresh_follows_names_when_schema_and_folder_indices_change() {
        use super::{
            Category, Scope,
            catalog::{Remap, State},
        };
        let table = |schema: &str, name: &str, relation| dbhero_engine::Table {
            schema: schema.into(),
            name: name.into(),
            relation,
            ..Default::default()
        };
        let old = vec![
            table("a", "customers", "Tables"),
            table("q", "gone", "Tables"),
            table("q", "orders", "Tables"),
            table("q", "recent", "Views"),
        ];
        let new = vec![
            table("q", "first", "Tables"),
            table("q", "orders", "Tables"),
            table("q", "recent", "Views"),
            table("z", "orders", "Tables"),
        ];
        let before = State::new(vec!["a".into(), "q".into()], &old, false);
        let after = State::new(vec!["q".into(), "z".into()], &new, false);
        let mut b = Branches::default();
        b.expand_schema("a");
        b.expand_schema("q");
        b.tables.extend([0, 1, 2]);
        b.groups
            .extend([(0, dbhero_engine::KEY), (2, dbhero_engine::COL)]);
        b.folded.insert(3);
        b.extra.insert((Scope::Schema(1), Category::Functions));
        b.extra.insert((Scope::Schema(0), Category::Types));
        let scope = dbhero_editor::IndexScope::new(
            before.namespace.path.clone(),
            before
                .schemas
                .iter()
                .map(|(name, _)| name.clone())
                .collect(),
            before.siblings.clone(),
        );
        let index = dbhero_editor::Index::new(&dbhero_engine::Source::demo(), &old, &scope);
        let positions = Remap::positions(&index, &new);
        b.sync(&Remap::new(&before, &old, &after, &new, positions), &after);
        assert!(b.root && b.database && b.schemas.contains("q"));
        assert!(!b.schemas.contains("a"));
        assert_eq!(b.tables.into_iter().collect::<Vec<_>>(), [1]);
        assert_eq!(
            b.groups.into_iter().collect::<Vec<_>>(),
            [(1, dbhero_engine::COL)]
        );
        assert_eq!(b.folded.into_iter().collect::<Vec<_>>(), [2]);
        assert_eq!(
            b.extra.into_iter().collect::<Vec<_>>(),
            [(Scope::Schema(0), Category::Functions)]
        );
    }
    #[test]
    fn large_folder_uses_runs_and_preserves_session_boundaries() {
        let mut tables: Vec<_> = (0..100_000)
            .map(|_| dbhero_engine::Table::default())
            .collect();
        let mid = 50_000;
        tables[mid].loaded = true;
        tables[mid].groups.push(dbhero_engine::Group {
            title: dbhero_engine::COL,
            items: vec![("field".into(), String::new()); 1000],
        });
        let mut b = Branches::default();
        let mut rows = Rows::default();
        rows.push(0, Root, 1);
        rows.folder(0, &tables, &b, 0..tables.len(), None);
        assert_eq!(rows.len, 100_002);
        assert_eq!(rows.runs.len(), 3);
        assert_eq!(rows.at(100_001), (0, Table(99_999)));
        b.tables.insert(mid);
        b.groups.insert((mid, dbhero_engine::COL));
        let mut rows = Rows::default();
        rows.push(0, Root, 1);
        rows.folder(0, &tables, &b, 0..tables.len(), None);
        rows.push(1, Root, 1);
        assert_eq!(rows.runs.len(), 7);
        assert_eq!(rows.at(mid + 2), (0, Table(mid)));
        assert_eq!(rows.at(mid + 3), (0, Group(mid, 0)));
        assert_eq!(rows.at(mid + 1003), (0, Member(mid, 0, 999)));
        assert_eq!(rows.at(mid + 1004), (0, Table(mid + 1)));
        assert_eq!(rows.root(1), 101_003);
        assert_eq!(rows.at(rows.root(1)), (1, Root));
        b.folded.insert(0);
        let mut rows = Rows::default();
        rows.folder(0, &tables, &b, 0..tables.len(), None);
        assert_eq!(rows.len, 1);
    }

    #[test]
    fn loaded_children_are_nested_without_reordering_the_other_connections() {
        let mut rows = Rows::default();
        rows.push(0, Root, 1);
        rows.push(0, Database, 1);
        for i in 0..10_000 {
            rows.sibling(0, i);
        }
        rows.push(2, Database, 1);
        for i in 10_001..20_000 {
            rows.sibling(0, i);
        }
        rows.push(0, ServerObjects, 1);
        rows.push(1, Root, 1);
        assert_eq!(rows.runs.len(), 7);
        assert_eq!(rows.at(10_001), (0, Sibling(9999)));
        assert_eq!(rows.at(10_002), (2, Database));
        assert_eq!(rows.at(10_003), (0, Sibling(10_001)));
        assert_eq!(rows.at(rows.root(1)), (1, Root));
    }
    #[test]
    fn search_keeps_absolute_indices_for_context_menu() {
        let tables: Vec<_> = (0..300)
            .map(|i| dbhero_engine::Table {
                name: format!("table_{i}"),
                ..Default::default()
            })
            .collect();
        let mut rows = Rows::default();
        rows.folder(
            1,
            &tables,
            &Branches::default(),
            120..300,
            Some("table_271"),
        );
        assert_eq!(rows.len, 2);
        assert_eq!(rows.at(1), (1, Table(271)));
    }
}
