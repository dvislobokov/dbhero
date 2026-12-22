use super::*;
use dbhero_core::i18n as tr;
use dbhero_engine::catalog::{Category, Entries};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
};

mod cache;
use cache::Detail;

/// Prepare the tree and completion index together on the metadata worker.
/// A large catalog must not allocate two strings per table on the UI thread.
pub struct Prepared {
    pub tables: Vec<Table>,
    pub state: State,
    pub language: std::sync::Arc<dbhero_editor::Index>,
    pub preferred: Option<usize>,
}

impl Prepared {
    // A console only needs a connection. Initial introspection can fail even
    // for a valid login. On refresh, keep the old catalog on any error.
    pub fn open(source: &Source, cancel: &dbhero_engine::Cancel) -> anyhow::Result<Self> {
        let result = source.catalog_cancel(cancel);
        cancel.check()?;
        Self::from_initial_catalog(source, result)
    }

    fn from_initial_catalog(
        source: &Source,
        result: anyhow::Result<dbhero_engine::Catalog>,
    ) -> anyhow::Result<Self> {
        let error = match result {
            Ok(catalog) => return Ok(Self::new(source, catalog)),
            Err(error) => error,
        };
        let Some(dbhero_engine::CatalogUnavailable(namespace)) = error.downcast_ref() else {
            return Err(error);
        };
        let mut prepared = Self::new(
            source,
            dbhero_engine::Catalog {
                namespace: namespace.clone(),
                ..Default::default()
            },
        );
        prepared.state.refresh_error = Some(format!("{error:#}"));
        Ok(prepared)
    }

    pub fn new(source: &Source, catalog: dbhero_engine::Catalog) -> Self {
        let dbhero_engine::Catalog {
            tables,
            schemas,
            namespace,
            siblings,
            monitoring,
        } = catalog;
        let mut state = State::new(schemas, &tables, source.pg());
        state.namespace = namespace;
        state.siblings = siblings;
        state.monitoring = monitoring;
        let preferred = tables
            .iter()
            .position(|t| t.name == "customers")
            .or_else(|| {
                tables.iter().position(|t| {
                    !source.pg()
                        || !matches!(t.schema.as_str(), "pg_catalog" | "information_schema")
                })
            });
        let scope = dbhero_editor::IndexScope::new(
            state.namespace.path.clone(),
            state.schemas.iter().map(|(name, _)| name.clone()).collect(),
            state.siblings.clone(),
        );
        let language = dbhero_editor::Index::new(source, &tables, &scope);
        Self {
            tables,
            state,
            language,
            preferred,
        }
    }
}

pub struct Changed(pub Option<Box<Remap>>);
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
            Self::Schema(_) => dbhero_engine::catalog::PG,
            Self::Database => dbhero_engine::catalog::PG_DATABASE,
            Self::Server => dbhero_engine::catalog::PG_SERVER,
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

/// Indices change when a relation sorts ahead of an open one. Match object
/// identities once per refresh, then discard the map after the UI event.
#[derive(Default)]
pub struct Remap {
    pub tables: Vec<Option<usize>>,
    pub folders: HashMap<usize, usize>,
    pub schemas: Vec<Option<usize>>,
}

impl Remap {
    pub(crate) fn positions(
        old: &dbhero_editor::Index,
        new_tables: &[Table],
    ) -> Vec<Option<usize>> {
        let by_name: HashMap<_, _> = new_tables
            .iter()
            .enumerate()
            .map(|(i, t)| ((t.schema.as_str(), t.name.as_str()), i))
            .collect();
        old.relation_names()
            .map(|name| by_name.get(&name).copied())
            .collect()
    }

    pub(crate) fn new(
        old: &State,
        tables: &[Table],
        next: &State,
        new_tables: &[Table],
        mut positions: Vec<Option<usize>>,
    ) -> Self {
        // ALTER can rename an open table before the language index is rebuilt.
        for &i in &old.renamed {
            positions[i] = new_tables
                .iter()
                .position(|t| t.schema == tables[i].schema && t.name == tables[i].name);
        }
        let schema_ids: HashMap<_, _> = next
            .schemas
            .iter()
            .enumerate()
            .map(|(i, (name, _))| (name, i))
            .collect();
        let schemas: Vec<_> = old
            .schemas
            .iter()
            .map(|(name, _)| schema_ids.get(name).copied())
            .collect();
        let mut folders = HashMap::new();
        for (s, ranges) in old.folders.iter().enumerate() {
            let Some(new_s) = schemas[s] else { continue };
            for range in ranges {
                if let Some(new) = next.folders[new_s]
                    .iter()
                    .find(|r| new_tables[r.start].relation == tables[range.start].relation)
                {
                    folders.insert(range.start, new.start);
                }
            }
        }
        Self {
            tables: positions,
            schemas,
            folders,
        }
    }

    pub fn branch(&self, (scope, kind): Branch) -> Option<Branch> {
        Some((
            match scope {
                Scope::Schema(i) => Scope::Schema((*self.schemas.get(i)?)?),
                other => other,
            },
            kind,
        ))
    }

    fn detail(&self, detail: Detail) -> Option<Detail> {
        match detail {
            Detail::Table(i) => Some(Detail::Table(self.tables.get(i).copied().flatten()?)),
            Detail::Group(k) => self.branch(k).map(Detail::Group),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Request {
    Refresh,
    Search,
    Table(usize),
    Group(Branch, usize),
    Count(Scope),
}
enum Reply {
    Refresh(Box<Prepared>, Vec<Option<usize>>),
    Search(dbhero_engine::search::Page),
    Table(Table),
    Group(Entries),
    Count(dbhero_engine::catalog::Counts),
}

pub struct Lookup {
    pub prefix: String,
    pub page: usize,
    pub result: Option<Result<dbhero_engine::search::Page, String>>,
}

#[derive(Default)]
pub struct State {
    pub lookup: Option<Lookup>,
    pub monitoring: dbhero_engine::stats::Access,
    pub namespace: dbhero_engine::Namespace,
    pub siblings: Vec<String>,
    pub revision: usize,
    pub refresh_error: Option<String>,
    pub schemas: Vec<(String, Range<usize>)>,
    pub folders: Vec<Vec<Range<usize>>>,
    queue: VecDeque<Request>,
    running: Option<dbhero_engine::Cancel>,
    cache: cache::Cache,
    renamed: HashSet<usize>,
    evicted: HashSet<Detail>,
    pages: HashMap<Branch, usize>,
    pub groups: HashMap<Branch, Result<Entries, String>>,
    pub errors: HashMap<usize, String>,
    pub counts: HashMap<Scope, dbhero_engine::catalog::Counts>,
}
impl State {
    pub fn hit(&self, index: usize) -> Option<&dbhero_engine::search::Hit> {
        self.lookup
            .as_ref()?
            .result
            .as_ref()?
            .as_ref()
            .ok()?
            .hits
            .get(index)
    }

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
    pub fn loading_table(&self, index: usize) -> bool {
        self.queued(Request::Table(index))
    }
    pub fn loading_group(&self, key: Branch) -> bool {
        self.pending()
            .any(|r| matches!(r, Request::Group(k,_) if *k==key))
    }
    fn pending(&self) -> impl Iterator<Item = &Request> {
        self.queue.iter().skip(usize::from(
            self.running
                .as_ref()
                .is_some_and(dbhero_engine::Cancel::requested),
        ))
    }
    fn queued(&self, request: Request) -> bool {
        self.pending().any(|r| *r == request)
    }
    fn cancel_where(&mut self, stale: impl Fn(Request) -> bool) {
        let mut first = true;
        self.queue.retain(|&r| {
            if std::mem::take(&mut first)
                && let Some(token) = &self.running
            {
                if stale(r) {
                    token.request()
                }
                // Keep the worker slot occupied until the canceled read returns.
                true
            } else {
                !stale(r)
            }
        });
    }
    fn enqueue(&mut self, request: Request) -> bool {
        if self.queued(request) && request != Request::Refresh {
            return false;
        }
        match request {
            Request::Refresh => self.cancel_where(|_| true),
            Request::Group(key, _) => {
                self.cancel_where(|r| matches!(r,Request::Group(k,_) if key==k))
            }
            _ => {}
        }
        let start = self.queue.is_empty();
        if request == Request::Search && !start && !self.refreshing() {
            self.queue.insert(1, request);
        } else {
            self.queue.push_back(request);
        }
        start
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        if let Some(cancel) = &self.catalog.running {
            cancel.request();
        }
    }
}

impl Workspace {
    fn track_detail(&mut self, detail: Detail, bytes: usize) {
        self.catalog.evicted.remove(&detail);
        self.catalog.cache.record(detail, bytes);
        let victims = self.catalog.cache.evict(|key| {
            key == detail || matches!(key, Detail::Table(i) if self.docs.iter().enumerate().any(|(n,d)|
                d.table_index()==Some(i) && (n==self.active || d.busy() || d.output.waiting_for_table()
                    || d.output.pending_edits() || d.output.editing())))
        });
        for victim in victims {
            self.catalog.evicted.insert(victim);
            match victim {
                Detail::Table(i) => cache::unload(&mut self.tables[i]),
                Detail::Group(k) => {
                    self.catalog.groups.remove(&k);
                }
            }
        }
    }

    pub fn cancel_hidden(&mut self, visible: impl Fn(Request, &Self) -> bool) {
        let hidden: HashSet<_> = self
            .catalog
            .pending()
            .copied()
            .filter(|&r| match r {
                Request::Refresh | Request::Search => false,
                Request::Table(i) if self.docs.iter().any(|d| d.table_index() == Some(i)) => false,
                _ => !visible(r, self),
            })
            .collect();
        if !hidden.is_empty() {
            self.catalog.cancel_where(|r| hidden.contains(&r));
        }
    }

    pub fn table_modified(
        &mut self,
        before: &dbhero_engine::diagram::TableId,
        after: &dbhero_engine::diagram::TableId,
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
        cache::unload(table);
        self.catalog.cache.forget(Detail::Table(index));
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
            if let Content::Designer(d) = &mut doc.content
                && d.original.as_ref() == Some(before)
            {
                let default_name = doc.name == format!("{}.{}", before.schema, before.name)
                    || doc.name == tr::designer_new_table();
                d.schema.clone_from(&after.schema);
                d.original = Some(after.clone());
                d.reset(w, cx);
                if default_name {
                    doc.name = format!("{}.{}", after.schema, after.name);
                }
            }
        }
        if before != after {
            self.catalog.renamed.insert(index);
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
        cx.emit(Changed(None));
    }
    pub fn clear_lookup(&mut self) {
        self.catalog.cancel_where(|r| r == Request::Search);
        self.catalog.lookup = None;
    }

    pub fn find_objects(&mut self, prefix: String, page: usize, cx: &mut Context<Self>) {
        self.clear_lookup();
        self.catalog.lookup = Some(Lookup {
            prefix,
            page,
            result: None,
        });
        if self.catalog.enqueue(Request::Search) {
            self.next_metadata(cx);
        }
        cx.emit(Changed(None));
    }
    // Tabs hold table indices. Resolve every open tab before replacing the catalog.
    fn replace_catalog(
        &mut self,
        catalog: Prepared,
        positions: Vec<Option<usize>>,
        cx: &mut Context<Self>,
    ) -> Result<Remap, String> {
        let Prepared {
            mut state,
            tables,
            language,
            ..
        } = catalog;
        let remap = Remap::new(&self.catalog, &self.tables, &state, &tables, positions);
        let find = |i: usize| remap.tables.get(i).copied().flatten();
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
        state.revision = self.catalog.revision + 1;
        state.lookup = self.catalog.lookup.take();
        state.evicted = self
            .catalog
            .evicted
            .iter()
            .filter_map(|&d| remap.detail(d))
            .collect();
        state.pages = self
            .catalog
            .pages
            .iter()
            .filter_map(|(&k, &page)| Some((remap.branch(k)?, page)))
            .collect();
        let old = (
            std::mem::replace(&mut self.language, language),
            std::mem::replace(&mut self.catalog, state),
            std::mem::replace(&mut self.tables, tables),
        );
        cx.background_executor()
            .spawn(async move {
                drop(old);
            })
            .detach();
        Ok(remap)
    }
    pub fn load_table(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.tables[i].loaded {
            self.catalog.cache.touch(Detail::Table(i));
        } else if !self.catalog.loading_table(i) {
            self.catalog.errors.remove(&i);
            cx.emit(Changed(None));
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
        self.catalog.pages.insert(key, page);
        self.catalog.cache.forget(Detail::Group(key));
        self.catalog.groups.remove(&key);
        cx.emit(Changed(None));
        if self.catalog.enqueue(Request::Group(key, page)) {
            self.next_metadata(cx);
        }
        cx.notify();
    }
    pub fn reveal_group(&mut self, key: Branch, cx: &mut Context<Self>) {
        if self.catalog.groups.contains_key(&key) {
            self.catalog.cache.touch(Detail::Group(key));
        } else if !self.catalog.loading_group(key) {
            let page = self.catalog.pages.get(&key).copied().unwrap_or_default();
            self.load_group(key, page, cx);
        }
    }

    /// Restore expanded branches in one pass. Reading everything that was ever
    /// expanded would immediately evict the recently used entries again.
    pub fn restore_details(
        &mut self,
        tables: Vec<usize>,
        groups: Vec<Branch>,
        cx: &mut Context<Self>,
    ) {
        let mut start = false;
        for i in tables {
            if !self.tables[i].loaded
                && !self.catalog.errors.contains_key(&i)
                && !self.catalog.evicted.contains(&Detail::Table(i))
            {
                start |= self.catalog.enqueue(Request::Table(i));
            }
        }
        for key in groups {
            if !self.catalog.groups.contains_key(&key)
                && !self.catalog.loading_group(key)
                && !self.catalog.evicted.contains(&Detail::Group(key))
            {
                let page = self.catalog.pages.get(&key).copied().unwrap_or_default();
                start |= self.catalog.enqueue(Request::Group(key, page));
            }
        }
        if start {
            self.next_metadata(cx);
        }
    }
    // Serialize catalog reads per connection. Repainting never starts a query.
    fn next_metadata(&mut self, cx: &mut Context<Self>) {
        let Some(&request) = self.catalog.queue.front() else {
            return;
        };
        let cancel = dbhero_engine::Cancel::default();
        self.catalog.running = Some(cancel.clone());
        let source = self.source.clone();
        let (schema, name) = match request {
            Request::Refresh => Default::default(),
            Request::Search => (
                String::new(),
                self.catalog.lookup.as_ref().unwrap().prefix.clone(),
            ),
            Request::Table(i) => (self.tables[i].schema.clone(), self.tables[i].name.clone()),
            Request::Group((scope, _), _) | Request::Count(scope) => (
                scope.name(&self.catalog).unwrap_or_default().to_owned(),
                String::new(),
            ),
        };
        let search_page = self.catalog.lookup.as_ref().map_or(0, |q| q.page);
        let previous = self.language.clone();
        let task = cx.background_executor().spawn(async move {
            match request {
                Request::Refresh => source.catalog_cancel(&cancel).and_then(|catalog| {
                    cancel.check()?;
                    let positions = Remap::positions(&previous, &catalog.tables);
                    cancel.check()?;
                    Ok(Reply::Refresh(
                        Box::new(Prepared::new(&source, catalog)),
                        positions,
                    ))
                }),
                Request::Search => source
                    .search_catalog(&name, search_page, &cancel)
                    .map(Reply::Search),
                Request::Table(_) => source
                    .describe_cancel(&schema, &name, &cancel)
                    .map(Reply::Table),
                Request::Count(scope) => source
                    .pg_counts_cancel(
                        matches!(scope, Scope::Schema(_)).then_some(schema.as_str()),
                        scope.pg_categories(),
                        &cancel,
                    )
                    .map(Reply::Count),
                Request::Group((_, kind), page) => source
                    .objects_cancel(&schema, kind, page, &cancel)
                    .map(Reply::Group),
            }
            .map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.catalog.queue.pop_front();
                if s.catalog.running.take().is_some_and(|job| job.requested()) {
                    s.next_metadata(cx);
                    cx.emit(Changed(None));
                    cx.notify();
                    return;
                }
                match (request, result) {
                    (Request::Refresh, Ok(Reply::Refresh(catalog, positions))) => {
                        // Access can change even when a dropped table prevents
                        // replacing the catalog of objects used by open tabs.
                        if s.catalog.monitoring != catalog.state.monitoring {
                            s.catalog.monitoring = catalog.state.monitoring.clone();
                            s.reset_monitor_access(cx);
                        }
                        match s.replace_catalog(*catalog, positions, cx) {
                            Err(e) => s.catalog.refresh_error = Some(e),
                            Ok(remap) => {
                                s.resume_diagram(cx);
                                cx.emit(Changed(Some(Box::new(remap))));
                                if let Some(q) = s.catalog.lookup.take() {
                                    s.find_objects(q.prefix, q.page, cx);
                                }
                                if let Some(i) = s.doc().table_index() {
                                    s.load_table(i, cx);
                                }
                                cx.notify();
                                return;
                            }
                        }
                    }
                    (Request::Refresh, Err(e)) => s.catalog.refresh_error = Some(e),
                    (Request::Search, result) => {
                        if let Some(q) = &mut s.catalog.lookup {
                            q.result = Some(result.map(|reply| match reply {
                                Reply::Search(page) => page,
                                _ => unreachable!(),
                            }));
                        }
                    }
                    (Request::Table(i), Ok(Reply::Table(t))) => {
                        if s.tables[i].schema == t.schema && s.tables[i].name == t.name {
                            let size = cache::table_bytes(&t);
                            s.tables[i] = t;
                            s.track_detail(Detail::Table(i), size);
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
                        let size = cache::group_bytes(&entries);
                        s.catalog.groups.insert(key, Ok(entries));
                        s.track_detail(Detail::Group(key), size);
                    }
                    (Request::Group(key, _), Err(e)) => {
                        s.catalog.groups.insert(key, Err(e));
                    }
                    _ => unreachable!(),
                }
                if request == Request::Refresh
                    && s.catalog
                        .lookup
                        .as_ref()
                        .is_some_and(|q| q.result.is_none())
                {
                    s.catalog.enqueue(Request::Search);
                }
                cx.emit(Changed(None));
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
        } else if self.catalog.loading_table(i) {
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
    fn superseded_pages_and_refreshes_cancel_only_their_own_reader() {
        let key = (super::Scope::Database, Category::Languages);
        let mut state = State::default();
        let token = dbhero_engine::Cancel::default();
        assert!(state.enqueue(Request::Group(key, 0)));
        state.running = Some(token.clone());
        assert!(!state.enqueue(Request::Table(7)));
        assert!(!token.requested());
        assert!(!state.enqueue(Request::Group(key, 2)));
        assert!(token.requested());
        assert!(!state.enqueue(Request::Group(key, 3)));
        assert_eq!(state.pending().count(), 2);
        assert!(state.queued(Request::Group(key, 3)));
        assert!(!state.queued(Request::Group(key, 2)));
        assert!(!state.enqueue(Request::Refresh));
        assert!(state.refreshing());
        assert_eq!(state.pending().count(), 1);
        assert!(!state.loading_group(key));
        assert!(!state.loading_table(7));
    }

    #[test]
    fn only_latest_search_and_refresh_survive_rapid_input() {
        let mut state = State::default();
        assert!(state.enqueue(Request::Search));
        let cancel = dbhero_engine::Cancel::default();
        state.running = Some(cancel.clone());
        assert!(!state.enqueue(Request::Table(42)));
        for _ in 0..100 {
            state.cancel_where(|job| job == Request::Search);
            assert!(!state.enqueue(Request::Search));
        }
        assert!(cancel.requested());
        assert_eq!(
            state.pending().copied().collect::<Vec<_>>(),
            [Request::Search, Request::Table(42)]
        );
        assert!(!state.enqueue(Request::Refresh));
        assert_eq!(
            state.pending().copied().collect::<Vec<_>>(),
            [Request::Refresh]
        );
        state.queue.pop_front();
        let refresh = dbhero_engine::Cancel::default();
        state.running = Some(refresh.clone());
        assert!(!state.enqueue(Request::Refresh));
        assert!(refresh.requested());
        assert_eq!(
            state.pending().copied().collect::<Vec<_>>(),
            [Request::Refresh]
        );
    }

    #[test]
    fn a_denied_catalog_keeps_the_console_database_but_a_failed_login_is_fatal() {
        use super::Prepared;
        let source = dbhero_engine::Source::demo();
        let namespace = dbhero_engine::Namespace::fixed("shop".into(), "main".into());
        let error =
            anyhow::anyhow!("denied").context(dbhero_engine::CatalogUnavailable(namespace.clone()));
        let prepared = Prepared::from_initial_catalog(&source, Err(error)).unwrap();
        assert_eq!(prepared.state.namespace, namespace);
        assert!(prepared.tables.is_empty() && prepared.preferred.is_none());
        assert!(
            prepared
                .state
                .refresh_error
                .as_deref()
                .unwrap()
                .contains("denied")
        );
        assert!(
            Prepared::from_initial_catalog(&source, Err(anyhow::anyhow!("login failed"))).is_err()
        );
    }

    #[test]
    fn cancelled_metadata_does_not_open_a_file() {
        let token = dbhero_engine::Cancel::default();
        token.request();
        let source = dbhero_engine::Source::demo();
        assert!(source.catalog_cancel(&token).is_err());
        assert!(source.describe_cancel("main", "customers", &token).is_err());
        assert!(
            source
                .objects_cancel("main", Category::Functions, 0, &token)
                .is_err()
        );
        assert!(source.describe("main", "customers").is_ok());
    }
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
