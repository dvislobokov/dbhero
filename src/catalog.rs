use super::*;
use crate::i18n as tr;
use db::catalog::{Category, Entries};
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
};

pub struct Changed;
impl EventEmitter<Changed> for Workspace {}

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub enum Scope {
    Schema(usize),
    Database,
    Server,
}
impl Scope {
    pub fn pg_categories(self) -> &'static [Category] {
        match self {
            Self::Schema(_) => db::catalog::PG,
            Self::Database => db::catalog::PG_DATABASE,
            Self::Server => db::catalog::PG_SERVER,
        }
    }
    pub fn name(self, state: &State) -> Option<&str> {
        match self {
            Self::Schema(i) => state.schemas.get(i).map(|s| s.0.as_str()),
            _ => None,
        }
    }
}
pub type Branch = (Scope, Category);
#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Refresh,
    Table(usize),
    Group(Branch, usize),
    Count(Scope),
}
enum Reply {
    Refresh(db::Catalog),
    Table(Table),
    Group(Entries),
    Count(db::catalog::Counts),
}

#[derive(Default)]
pub struct State {
    pub monitoring: db::stats::Access,
    pub namespace: db::Namespace,
    pub siblings: Vec<String>,
    pub revision: usize,
    pub refresh_error: Option<String>,
    pub schemas: Vec<(String, Range<usize>)>,
    pub folders: Vec<Vec<Range<usize>>>,
    queue: VecDeque<Request>,
    pub groups: HashMap<Branch, Result<Entries, String>>,
    pub errors: HashMap<usize, String>,
    pub counts: HashMap<Scope, db::catalog::Counts>,
}
impl State {
    pub fn new(mut names: Vec<String>, tables: &[Table], pg: bool) -> Self {
        if pg && !names.iter().any(|name| name == "pg_catalog") {
            names.push("pg_catalog".into());
        }
        let mut start = 0;
        let schemas: Vec<_> = names
            .into_iter()
            .map(|name| {
                let first = start;
                while start < tables.len() && tables[start].schema == name {
                    start += 1;
                }
                (name, first..start)
            })
            .collect();
        let folders = schemas
            .iter()
            .map(|(_, range)| {
                let mut first = range.start;
                let mut folders = vec![];
                while first < range.end {
                    let relation = tables[first].relation;
                    let end = first
                        + tables[first..range.end].partition_point(|t| t.relation == relation);
                    folders.push(first..end);
                    first = end;
                }
                folders
            })
            .collect();
        Self {
            folders,
            schemas,
            ..Default::default()
        }
    }
    pub fn refreshing(&self) -> bool {
        self.queue.contains(&Request::Refresh)
    }
    fn enqueue(&mut self, request: Request) -> bool {
        if self.queue.contains(&request) {
            return false;
        }
        let start = self.queue.is_empty();
        self.queue.push_back(request);
        start
    }
}
impl Workspace {
    pub fn table_modified(
        &mut self,
        before: &db::diagram::TableId,
        after: &db::diagram::TableId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .tables
            .iter()
            .position(|t| t.schema == before.schema && t.name == before.name)
        else {
            return;
        };
        let table = &mut self.tables[index];
        table.name.clone_from(&after.name);
        table.loaded = false;
        table.groups.clear();
        table.ddl.clear();
        table.fields.clear();
        table.primary.clear();
        table.links.clear();
        self.catalog.errors.remove(&index);
        for doc in &mut self.docs {
            if doc.table_index() == Some(index) {
                if doc.name == format!("{}.{}", before.schema, before.name) {
                    doc.name = format!("{}.{}", after.schema, after.name);
                }
                doc.member_focus = None;
                if doc.output.started {
                    doc.output.reload_after_ddl(w, cx);
                }
            }
            if before != after
                && let Content::Diagram(diagram) = &mut doc.content
            {
                let default_name = doc.name == diagram.snapshot().title();
                let title = diagram.rename_table(before, after);
                if default_name {
                    doc.name = title
                }
            }
        }
        if before != after {
            self.history.rename_table(before, after);
            self.save_tabs_later(cx);
        }
        cx.notify();
    }

    pub fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        self.catalog.refresh_error = None;
        if self.catalog.enqueue(Request::Refresh) {
            self.next_metadata(cx);
        }
        cx.emit(Changed);
    }
    // Tabs hold table indices. Resolve every open tab before replacing the catalog.
    fn replace_catalog(&mut self, catalog: db::Catalog) -> Result<(), String> {
        let find = |i: usize| {
            let old = &self.tables[i];
            catalog
                .tables
                .iter()
                .position(|t| t.schema == old.schema && t.name == old.name)
        };
        let mut updates = vec![];
        for doc in &mut self.docs {
            if let Content::Table { index, .. } = &mut doc.content {
                let next = find(*index).ok_or_else(|| tr::object_missing(&doc.name))?;
                updates.push((index, next));
            }
        }
        for (index, next) in updates {
            *index = next;
        }
        self.current = self.current.and_then(find);
        let mut state = State::new(catalog.schemas, &catalog.tables, self.source.pg());
        state.namespace = catalog.namespace;
        state.siblings = catalog.siblings;
        state.monitoring = catalog.monitoring;
        state.revision = self.catalog.revision + 1;
        self.language = editor::Index::new(&self.source, &catalog.tables, &state);
        self.catalog = state;
        self.tables = catalog.tables;
        Ok(())
    }
    pub fn load_table(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.tables[i].loaded && !self.catalog.queue.contains(&Request::Table(i)) {
            self.catalog.errors.remove(&i);
            cx.emit(Changed);
            if self.catalog.enqueue(Request::Table(i)) {
                self.next_metadata(cx);
            }
        }
    }
    pub fn load_counts(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.source.pg()
            && !self.catalog.counts.contains_key(&scope)
            && self.catalog.enqueue(Request::Count(scope))
        {
            self.next_metadata(cx);
        }
    }
    pub fn load_group(&mut self, key: Branch, page: usize, cx: &mut Context<Self>) {
        self.catalog.groups.remove(&key);
        cx.emit(Changed);
        if self.catalog.enqueue(Request::Group(key, page)) {
            self.next_metadata(cx);
        }
        cx.notify();
    }
    // Serialize catalog reads per connection. Repainting never starts a query.
    fn next_metadata(&mut self, cx: &mut Context<Self>) {
        let Some(&request) = self.catalog.queue.front() else {
            return;
        };
        let source = self.source.clone();
        let (schema, name) = match request {
            Request::Refresh => Default::default(),
            Request::Table(i) => (self.tables[i].schema.clone(), self.tables[i].name.clone()),
            Request::Group((scope, _), _) | Request::Count(scope) => (
                scope.name(&self.catalog).unwrap_or_default().to_owned(),
                String::new(),
            ),
        };
        let task = cx.background_executor().spawn(async move {
            match request {
                Request::Refresh => source.catalog().map(Reply::Refresh),
                Request::Table(_) => source.describe(&schema, &name).map(Reply::Table),
                Request::Count(scope) => source
                    .pg_counts(
                        matches!(scope, Scope::Schema(_)).then_some(schema.as_str()),
                        scope.pg_categories(),
                    )
                    .map(Reply::Count),
                Request::Group((_, kind), page) => {
                    source.objects(&schema, kind, page).map(Reply::Group)
                }
            }
            .map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.catalog.queue.pop_front();
                match (request, result) {
                    (Request::Refresh, Ok(Reply::Refresh(catalog))) => {
                        // Access can change even when a dropped table prevents
                        // replacing the catalog of objects used by open tabs.
                        if s.catalog.monitoring != catalog.monitoring {
                            s.catalog.monitoring = catalog.monitoring.clone();
                            s.reset_monitor_access(cx);
                        }
                        if let Err(e) = s.replace_catalog(catalog) {
                            s.catalog.refresh_error = Some(e);
                        } else {
                            s.resume_diagram(cx);
                            if let Some(i) = s.doc().table_index() {
                                s.load_table(i, cx);
                            }
                            cx.emit(Changed);
                            cx.notify();
                            return;
                        }
                    }
                    (Request::Refresh, Err(e)) => s.catalog.refresh_error = Some(e),
                    (Request::Table(i), Ok(Reply::Table(t))) => {
                        if s.tables[i].schema == t.schema && s.tables[i].name == t.name {
                            s.tables[i] = t;
                        }
                    }
                    (Request::Table(i), Err(e)) => {
                        s.catalog.errors.insert(i, e);
                    }
                    (Request::Count(scope), Ok(Reply::Count(counts))) => {
                        s.catalog.counts.insert(scope, counts);
                    }
                    // Counts are optional. Keep the categories usable under limited rights.
                    (Request::Count(_), Err(_)) => {}
                    (Request::Group(key, _), Ok(Reply::Group(entries))) => {
                        s.catalog.groups.insert(key, Ok(entries));
                    }
                    (Request::Group(key, _), Err(e)) => {
                        s.catalog.groups.insert(key, Err(e));
                    }
                    _ => unreachable!(),
                }
                cx.emit(Changed);
                s.next_metadata(cx);
                cx.notify()
            });
        })
        .detach();
    }

    pub fn metadata_status(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let mut status = col().ml_5().p_1().text_xs().text_color(p.muted);
        if let Some(err) = self.catalog.errors.get(&i) {
            status = status.child(div().text_color(p.bad).child(err.clone()))
        } else if self.catalog.queue.contains(&Request::Table(i)) {
            return status.child(tr::loading_structure());
        }
        status.child(
            p.button(("load-structure", i), "refresh", tr::load_structure())
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.load_table(i, cx);
                    cx.notify()
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Category, Request, State, Table};
    #[test]
    fn groups_include_schemas_without_tables() {
        let tables = vec![
            Table {
                schema: "a".into(),
                ..Default::default()
            },
            Table {
                schema: "c".into(),
                ..Default::default()
            },
        ];
        let mut state = State::new(vec!["a".into(), "b".into(), "c".into()], &tables, true);
        assert_eq!(state.schemas[1].1, 1..1);
        assert_eq!(state.schemas[2].1, 1..2);
        assert_eq!(state.schemas[3].0, "pg_catalog");
        assert!(state.enqueue(Request::Table(1)));
        assert!(!state.enqueue(Request::Table(1)));
        assert!(!state.enqueue(Request::Group(
            (super::Scope::Schema(1), Category::Types),
            0
        )));
        assert_eq!(state.queue.len(), 2);
    }
}
