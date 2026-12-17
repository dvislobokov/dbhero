use super::{Session, Shell};
use crate::i18n as tr;
use crate::{Page, Workspace, browser, catalog, db, ui::*};
use catalog::Branch;
use db::catalog::{Category, PAGE_SIZE};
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

#[derive(Default)]
pub(super) struct Branches {
    revision: usize,
    root: bool,
    schemas: HashSet<String>,
    folded: HashSet<usize>,
    tables: BTreeSet<usize>,
    groups: HashSet<(usize, &'static str)>,
    extra: HashSet<Branch>,
}
impl Branches {
    pub(super) fn new(view: &Workspace) -> Self {
        let mut b = Self {
            root: true,
            ..Default::default()
        };
        if let Some(i) = view.current {
            b.schemas.insert(view.tables[i].schema.clone());
            b.tables.insert(i);
            b.groups.insert((i, db::COL));
        } else if let Some((schema, _)) = view.catalog.schemas.first() {
            b.schemas.insert(schema.clone());
        }
        b
    }
    pub(super) fn sync(&mut self, view: &Workspace) {
        if self.revision != view.catalog.revision {
            self.revision = view.catalog.revision;
            self.folded.clear();
            self.tables.clear();
            self.groups.clear();
            self.extra.clear();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Root,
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
        self.runs[self.runs.partition_point(|r| r.session < s)].start
    }
    fn at(&self, index: usize) -> (usize, Node) {
        let r = &self.runs[self.runs.partition_point(|r| r.start <= index) - 1];
        let offset = index - r.start;
        (
            r.session,
            match r.first {
                Table(i) => Table(i + offset),
                Member(i, g, n) => Member(i, g, n + offset),
                Entry(k, n) => Entry(k, n + offset),
                node => node,
            },
        )
    }
    fn details(&mut self, s: usize, tables: &[db::Table], b: &Branches, i: usize, search: bool) {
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
        tables: &[db::Table],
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
    fn append(&mut self, s: usize, session: &Session, q: &str, cx: &App) {
        let v = session.view.read(cx);
        let b = &session.branches;
        self.push(s, Root, 1);
        if v.catalog.refresh_error.is_some() {
            self.push(s, Error, 1);
        }
        if !b.root && q.is_empty() {
            return;
        }
        let all =
            session.name.to_lowercase().contains(q) || v.source.label().to_lowercase().contains(q);
        let kinds = if v.source.pg() {
            db::catalog::PG
        } else {
            db::catalog::SQLITE
        };
        for (i, (schema, _)) in v.catalog.schemas.iter().enumerate() {
            let start = self.runs.len();
            self.push(s, Schema(i), 1);
            if !b.schemas.contains(schema) && q.is_empty() {
                continue;
            }
            let filter = (!all && !schema.to_lowercase().contains(q)).then_some(q);
            for range in &v.catalog.folders[i] {
                self.folder(s, &v.tables, b, range.clone(), filter);
            }
            for &kind in kinds {
                let k = (i, kind);
                let page = v.catalog.groups.get(&k);
                let entries = page.and_then(|r| r.as_ref().ok());
                let matches = filter.is_none_or(|q| kind.label().to_lowercase().contains(q));
                if !matches
                    && !entries
                        .is_some_and(|p| p.items.iter().any(|(n, _)| n.to_lowercase().contains(q)))
                {
                    continue;
                }
                self.push(s, Extra(k), 1);
                if b.extra.contains(&k) || (!q.is_empty() && page.is_some()) {
                    self.push(s, Pager(k), 1);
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
            if filter.is_some() && self.runs.len() == start + 1 {
                self.runs.pop();
                self.len -= 1;
            }
        }
    }
}

pub(super) struct Tree {
    pub(super) find: Entity<InputState>,
    pub(super) rows: Rows,
    pub(super) scroll: UniformListScrollHandle,
    query: String,
}
impl Tree {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Shell>) -> Self {
        let find = cx.new(|cx| InputState::new(w, cx).placeholder(tr::search_objects()));
        cx.subscribe(&find, |s, find, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                s.tree.query = find.read(cx).value().trim().to_lowercase();
                s.reindex(cx);
                s.tree.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
            }
        })
        .detach();
        Self {
            find,
            rows: Rows::default(),
            scroll: UniformListScrollHandle::new(),
            query: String::new(),
        }
    }
}

impl Shell {
    pub(super) fn reindex(&mut self, cx: &mut Context<Self>) {
        let mut rows = Rows::default();
        for (i, s) in self.sessions.iter().enumerate() {
            rows.append(i, s, &self.tree.query, cx);
        }
        self.tree.rows = rows;
        cx.notify();
    }
    pub(super) fn browser(&self, cx: &mut Context<Self>) -> Div {
        use gpui_component::scroll::ScrollableElement;
        let p = Palette::new(self.preferences.light);
        let list = uniform_list(
            "objects",
            self.tree.rows.len,
            cx.processor(|s, range: Range<usize>, _, cx| {
                range.map(|i| s.line(i, cx)).collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(self.tree.scroll.clone());
        col()
            .size_full()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.line)
            .child(
                p.strip()
                    .gap_1()
                    .child(bold(tr::objects()).min_w_0().truncate())
                    .child(div().flex_1())
                    .child(
                        p.button("new-connection", "plus", tr::connection())
                            .px_1()
                            .on_click(cx.listener(|s, _, w, cx| s.manage(w, cx))),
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
                        div().min_w_0().flex_1().child(
                            Input::new(&self.tree.find)
                                .small()
                                .prefix(glyph("search"))
                                .cleanable(true),
                        ),
                    )
                    .child(
                        p.button("collapse-connections", "collapse", "")
                            .px_1()
                            .tooltip(|w, cx| Tooltip::new(tr::collapse_all()).build(w, cx))
                            .on_click(cx.listener(|s, _, w, cx| {
                                for session in &mut s.sessions {
                                    session.branches.root = false;
                                }
                                if !s.tree.find.read(cx).value().is_empty() {
                                    s.tree.query.clear();
                                    s.tree.find.update(cx, |v, cx| v.set_value("", w, cx));
                                }
                                s.reindex(cx);
                                s.tree.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
                            })),
                    ),
            )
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
        let (s, node) = self.tree.rows.at(row_id);
        let session = &self.sessions[s];
        let b = &session.branches;
        let v = session.view.read(cx);
        let p = Palette::new(self.preferences.light);
        let active = s == self.active;
        let h = px(if self.sessions[self.active].view.read(cx).compact {
            24.
        } else {
            28.
        });
        let searching = !self.tree.query.is_empty();
        let mut info = String::new();
        let mut color = p.muted;
        let (level, open, icon, title) = match node {
            Root => {
                let name = v.source.label();
                if v.catalog.refreshing() {
                    info = tr::refreshing().into();
                } else if name != session.name {
                    info = name;
                }
                (0, Some(b.root || searching), "", session.name.clone())
            }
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
                    1,
                    Some(b.schemas.contains(name) || searching),
                    "schema",
                    name.clone(),
                )
            }
            Folder(i, len) => {
                info = len.to_string();
                (
                    2,
                    Some(!b.folded.contains(&i) || searching),
                    "folder",
                    db::label(v.tables[i].relation).to_owned(),
                )
            }
            Table(i) => {
                let t = &v.tables[i];
                (
                    3,
                    Some(b.tables.contains(&i) || searching && t.loaded),
                    if t.view { "panel" } else { "grid" },
                    t.name.clone(),
                )
            }
            Status(i) => {
                let label = if let Some(e) = v.catalog.errors.get(&i) {
                    color = p.bad;
                    tr::retry_error(e)
                } else {
                    tr::loading_structure().into()
                };
                (4, None, "refresh", label)
            }
            Group(i, g) => {
                let group = &v.tables[i].groups[g];
                info = group.items.len().to_string();
                (
                    4,
                    Some(b.groups.contains(&(i, group.title)) || searching),
                    browser::symbol(group.title),
                    db::label(group.title).into(),
                )
            }
            Member(i, g, n) => {
                let group = &v.tables[i].groups[g];
                let (name, detail) = &group.items[n];
                if matches!(group.title, db::COL | db::FK) {
                    info = detail.clone();
                }
                let icon = if group.title == db::COL {
                    if detail.ends_with("· PK") {
                        "key"
                    } else {
                        "doc"
                    }
                } else {
                    browser::symbol(group.title)
                };
                (5, None, icon, name.clone())
            }
            Extra(k) => {
                let icon = match k.1 {
                    Category::Functions
                    | Category::Procedures
                    | Category::Aggregates
                    | Category::WindowFunctions => "code",
                    Category::Types | Category::Domains | Category::Storage => "types",
                    Category::Sequences => "hash",
                    _ => "folder",
                };
                (
                    2,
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
                (3, None, "", name.clone())
            }
        };
        let selected = active && matches!(node,Table(i) if v.current==Some(i));
        let root = node == Root;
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
                d.font_weight(FontWeight::SEMIBOLD)
                    .when(active, |d| d.bg(p.selected).text_color(p.blue))
            })
            .when(color == p.bad, |d| d.text_color(p.bad))
            .on_click(cx.listener(move |shell, e: &ClickEvent, w, cx| {
                shell.click(s, node, e.click_count() >= 2, w, cx)
            }));
        if let Some(expanded) = open {
            line = line.child(
                p.button("expand", if expanded { "down" } else { "right" }, "")
                    .w(px(18.))
                    .h(h)
                    .px_0()
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        cx.stop_propagation();
                        shell.toggle(s, node, cx);
                    })),
            );
        } else {
            line = line.child(div().w(px(12.)).flex_none());
        }
        if root {
            line = line.child(logo(if v.source.pg() { 2 } else { 1 }, 18.));
        } else if !icon.is_empty() {
            line =
                line.child(glyph(icon).text_color(if open == Some(true) { p.blue } else { color }));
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
            .pl(px(44.))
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
            None => line.child(tr::loading()),
        }
        .into_any_element()
    }

    fn toggle(&mut self, s: usize, node: Node, cx: &mut Context<Self>) {
        let session = &mut self.sessions[s];
        let b = &mut session.branches;
        session.view.update(cx, |v, cx| match node {
            Root => b.root = !b.root,
            Schema(i) => {
                let name = &v.catalog.schemas[i].0;
                if !b.schemas.remove(name) {
                    b.schemas.insert(name.clone());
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
                if !v.catalog.groups.contains_key(&k) {
                    v.load_group(k, 0, cx);
                }
            }
            _ => {}
        });
        self.reindex(cx);
    }
    fn click(
        &mut self,
        s: usize,
        node: Node,
        double: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match node {
            Root => {
                let was_active = s == self.active;
                self.select(s, w, cx);
                if was_active || !self.sessions[s].branches.root {
                    self.toggle(s, node, cx);
                }
            }
            Schema(_) | Folder(..) | Extra(_) => self.toggle(s, node, cx),
            Table(i) | Group(i, _) | Member(i, ..) => {
                if self.active != s {
                    self.select(s, w, cx);
                }
                self.sessions[s].view.update(cx, |v, cx| {
                    if !matches!(node, Table(_)) {
                        v.open_table(i, Some(Page::Structure), w, cx);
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
                if let Some(Ok(p)) = self.sessions[s].view.read(cx).catalog.groups.get(&k) {
                    cx.write_to_clipboard(ClipboardItem::new_string(p.items[n].0.clone()));
                }
            }
            Pager(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Branches, Node::*, Rows, db};
    #[test]
    fn large_folder_uses_runs_and_preserves_session_boundaries() {
        let mut tables: Vec<_> = (0..100_000).map(|_| db::Table::default()).collect();
        let mid = 50_000;
        tables[mid].loaded = true;
        tables[mid].groups.push(db::Group {
            title: db::COL,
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
        b.groups.insert((mid, db::COL));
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
    fn search_keeps_absolute_indices_for_context_menu() {
        let tables: Vec<_> = (0..300)
            .map(|i| db::Table {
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
