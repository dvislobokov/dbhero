//! Automatic recovery is per data source. It never contains database results or connection settings.
use super::*;
use anyhow::{Context as _, Result, ensure};
use dbhero_core::i18n as tr;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

const MAX_CLOSED: usize = 30;

#[cfg(test)]
mod tests {
    use super::{History, MAX_CLOSED, Saved, Snapshot, Source, Store, Tab, source_key};
    use std::{collections::VecDeque, fs, sync::Arc};

    fn tab(position: usize) -> Tab {
        Tab {
            name: format!("Черновик {position}"),
            position,
            pinned: position == 0,
            content: Saved::Sql {
                text: format!("SELECT 'тест {position}'"),
                schema: Some("archive".into()),
                path: Some("example.sql".into()),
                original: Some("SELECT 1".into()),
                cursor: lsp_types::Position::new(0, 7),
            },
        }
    }

    #[test]
    fn latest_write_survives_restart_with_tabs_and_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.json");
        let (store, initial) = Store::open(path.clone()).unwrap();
        assert!(initial.is_none());
        assert!(Store::open(path.clone()).is_err());
        let mut snapshot = Snapshot {
            version: 1,
            active: 1,
            open: vec![tab(0), tab(1)],
            closed: Arc::new(VecDeque::from([tab(2)])),
        };
        store.commit(2, &snapshot).unwrap();
        snapshot.active = 0;
        snapshot.open.clear();
        store.commit(1, &snapshot).unwrap();
        drop(store);
        let (_store, saved) = Store::open(path).unwrap();
        let saved = saved.unwrap();
        assert_eq!(saved.active, 1);
        assert!(saved.open[0].pinned);
        assert_eq!(saved.closed[0].position, 2);
        let Saved::Sql {
            text,
            cursor,
            original,
            schema,
            path,
        } = &saved.open[1].content
        else {
            panic!()
        };
        assert_eq!(text, "SELECT 'тест 1'");
        assert_eq!(cursor.character, 7);
        assert_eq!(original.as_deref(), Some("SELECT 1"));
        assert_eq!(schema.as_deref(), Some("archive"));
        assert_eq!(path.as_deref(), Some(std::path::Path::new("example.sql")));
    }

    #[test]
    fn closing_a_workspace_releases_its_lock_even_with_a_duplicate_handle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let (store, _) = Store::open(path.clone()).unwrap();
        let duplicate = store.lock.try_clone().unwrap();
        assert!(Store::open(path.clone()).is_err());
        drop(store);
        let (reopened, _) = Store::open(path.clone()).unwrap();
        drop(duplicate);
        assert!(Store::open(path.clone()).is_err());
        drop(reopened);
        assert!(Store::open(path).is_ok());
    }

    #[test]
    fn table_rename_updates_recovery_but_preserves_custom_titles_and_sql() {
        use crate::Page;
        use dbhero_engine::diagram::TableId;
        let before = TableId::new("app", "items");
        let after = TableId::new("app", "stock");
        let mut history = History::default();
        let mut sql = tab(0);
        let Saved::Sql { text, .. } = &mut sql.content else {
            unreachable!()
        };
        *text = "SELECT * FROM app.items".into();
        history.remember(sql);
        for (i, (schema, title)) in [
            ("app", "app.items"),
            ("app", "Custom title"),
            ("archive", "archive.items"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut item = tab(i + 1);
            item.content = Saved::Table {
                schema: schema.into(),
                table: "items".into(),
                page: Page::Structure,
            };
            item.name = title.into();
            history.remember(item);
        }
        let saved = history.closed.clone();
        history.rename_table(&before, &after);
        assert_eq!(saved[2].name, "app.items");
        let closed = &history.closed;
        assert_eq!(closed[0].name, "archive.items");
        assert_eq!(closed[1].name, "Custom title");
        assert_eq!(closed[2].name, "app.stock");
        assert!(
            matches!(&closed[1].content,Saved::Table{table,page:Page::Structure,..} if table == "stock")
        );
        assert!(
            matches!(&closed[3].content,Saved::Sql{text,..} if text == "SELECT * FROM app.items")
        );
    }

    #[test]
    fn table_rename_follows_designer_tabs_but_not_new_table_drafts() {
        let before = dbhero_engine::diagram::TableId::new("app", "items");
        let after = dbhero_engine::diagram::TableId::new("app", "stock");
        let mut history = History::default();
        for (name, table) in [("app.items", Some("items")), ("Draft", None)] {
            let mut item = tab(0);
            item.name = name.into();
            item.content = Saved::Designer {
                schema: "app".into(),
                table: table.map(str::to_owned),
            };
            history.remember(item);
        }
        history.rename_table(&before, &after);
        assert_eq!(history.closed[0].name, "Draft");
        assert!(matches!(
            &history.closed[0].content,
            Saved::Designer { table: None, .. }
        ));
        assert_eq!(history.closed[1].name, "app.stock");
        assert!(matches!(
            &history.closed[1].content,
            Saved::Designer { schema, table: Some(table) } if schema == "app" && table == "stock"
        ));
    }

    #[test]
    fn designer_recovery_shape_is_stable() {
        let saved: Saved =
            serde_json::from_str(r#"{"Designer":{"schema":"app","table":"items"}}"#).unwrap();
        assert!(
            matches!(saved, Saved::Designer { ref schema, table: Some(ref t) } if schema == "app" && t == "items")
        );
        let draft: Saved =
            serde_json::from_str(r#"{"Designer":{"schema":"app","table":null}}"#).unwrap();
        assert!(matches!(draft, Saved::Designer { table: None, .. }));
    }

    #[test]
    fn recent_tabs_are_bounded_and_newest_first() {
        let mut history = History::default();
        for i in 0..MAX_CLOSED + 2 {
            history.remember(tab(i));
        }
        assert_eq!(history.closed.len(), MAX_CLOSED);
        assert_eq!(history.closed[0].position, MAX_CLOSED + 1);
        assert_eq!(history.closed.back().unwrap().position, 2);
    }

    #[test]
    fn sources_with_the_same_filename_do_not_share_history() {
        let a = Source::File("first/data.sqlite".into());
        let b = Source::File("second/data.sqlite".into());
        assert_ne!(source_key(&a), source_key(&b));
        assert_ne!(source_key(&a), source_key(&Source::demo()));
    }

    #[test]
    fn corrupt_history_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.json");
        fs::write(&path, "broken").unwrap();
        assert!(Store::open(path.clone()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "broken");
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Tab {
    name: String,
    pinned: bool,
    position: usize,
    content: Saved,
}

#[derive(Clone, Serialize, Deserialize)]
enum Saved {
    Monitor,
    Diagram(crate::diagram::SavedDiagram),
    Sql {
        text: String,
        #[serde(default)]
        schema: Option<String>,
        path: Option<PathBuf>,
        original: Option<String>,
        cursor: lsp_types::Position,
    },
    Table {
        schema: String,
        table: String,
        page: Page,
    },
    Designer {
        schema: String,
        table: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    active: usize,
    open: Vec<Tab>,
    closed: Arc<VecDeque<Tab>>,
}

impl Tab {
    fn capture(doc: &Document, position: usize, tables: &[Table], cx: &App) -> Option<Self> {
        let content = match &doc.content {
            Content::PlanFile(_) => return None,
            Content::Monitor(_) => Saved::Monitor,
            Content::Diagram(view) => Saved::Diagram(view.snapshot()),
            Content::Sql(c) => {
                let input = c.editor.read(cx);
                Saved::Sql {
                    text: input.value().to_string(),
                    schema: c.schema.clone(),
                    path: c.path.clone(),
                    original: c.dirty.then(|| c.saved.clone()),
                    cursor: input.cursor_position(),
                }
            }
            Content::Table { index, page } => Saved::Table {
                schema: tables[*index].schema.clone(),
                table: tables[*index].name.clone(),
                page: *page,
            },
            Content::Designer(d) => Saved::Designer {
                schema: d.schema.clone(),
                table: d.original.as_ref().map(|t| t.name.clone()),
            },
        };
        Some(Self {
            name: doc.name.clone(),
            pinned: doc.pinned,
            position,
            content,
        })
    }

    fn restore(
        &self,
        workspace: &mut Workspace,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Option<Document> {
        let id = workspace.allocate_id();
        let mut doc = match &self.content {
            Saved::Diagram(saved) => Document::new_diagram(id, saved.clone(), w, cx),
            Saved::Monitor => {
                if !workspace.catalog.monitoring.available() {
                    return None;
                }
                Document::monitor(id, w, cx)
            }
            Saved::Sql {
                text,
                schema,
                path,
                original,
                cursor,
            } => {
                let mut doc = Document::console(
                    id,
                    self.name.clone(),
                    text.clone(),
                    workspace.source.dialect(),
                    w,
                    cx,
                );
                let c = doc.sql_mut()?;
                c.schema.clone_from(schema);
                c.path = path.clone();
                if let Some(original) = original {
                    c.saved.clone_from(original);
                    c.dirty = text != original;
                }
                c.editor
                    .update(cx, |input, cx| input.set_cursor_position(*cursor, w, cx));
                doc
            }
            Saved::Table {
                schema,
                table,
                page,
            } => {
                let index = workspace
                    .tables
                    .iter()
                    .position(|t| t.schema == *schema && t.name == *table)?;
                Document::table(id, index, &workspace.tables[index], *page, w, cx)
            }
            Saved::Designer { schema, table } => match table {
                Some(name) => {
                    let exists = workspace
                        .tables
                        .iter()
                        .any(|t| t.schema == *schema && t.name == *name && !t.view);
                    if !exists {
                        return None;
                    }
                    let target = dbhero_engine::diagram::TableId::new(schema, name);
                    Document::new_designer(
                        id,
                        workspace.source.clone(),
                        schema.clone(),
                        Some(target),
                        w,
                        cx,
                    )
                }
                None => Document::new_designer(
                    id,
                    workspace.source.clone(),
                    schema.clone(),
                    None,
                    w,
                    cx,
                ),
            },
        };
        doc.pinned = self.pinned;
        Some(doc)
    }

    fn label(&self) -> String {
        match &self.content {
            Saved::Sql { text, .. } => {
                let preview = text
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(42)
                    .collect::<String>();
                if !preview.is_empty() {
                    return format!("{} · {preview}", self.name);
                }
                self.name.clone()
            }
            Saved::Table { .. } => self.name.clone(),
            Saved::Designer { .. } => self.name.clone(),
            Saved::Monitor => tr::statistics().into(),
            Saved::Diagram(saved) => saved.title(),
        }
    }
}

pub(super) fn source_key(source: &Source) -> String {
    let mut hash = Sha256::new();
    match source {
        Source::Demo(_) => hash.update(b"demo"),
        Source::File(path) | Source::DuckDb(path) => {
            hash.update(if matches!(source, Source::DuckDb(_)) {
                b"duckdb".as_slice()
            } else {
                b"sqlite".as_slice()
            });
            hash.update(
                fs::canonicalize(path)
                    .as_deref()
                    .unwrap_or(path)
                    .as_os_str()
                    .as_encoded_bytes(),
            );
        }
        Source::Postgres(profile) => profile.hash_source(&mut hash),
        Source::Server(profile) => profile.hash_source(&mut hash),
        Source::Driver(profile) => profile.hash_source(&mut hash),
    }
    format!("{:x}", hash.finalize())
}

struct Store {
    path: PathBuf,
    lock: File,
    written: Mutex<u64>,
}

impl Drop for Store {
    fn drop(&mut self) {
        // A child starting concurrently can still hold a duplicate file
        // descriptor. Release ownership when the last Store user exits.
        let _ = self.lock.unlock();
    }
}

impl Store {
    fn open(path: PathBuf) -> Result<(Self, Option<Snapshot>)> {
        let dir = path.parent().context(tr::history_dir())?;
        fs::create_dir_all(dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock().context(tr::history_in_use())?;
        let store = Self {
            path,
            lock,
            written: Mutex::new(0),
        };
        let snapshot = match File::open(&store.path) {
            Ok(file) => {
                let snapshot: Snapshot = serde_json::from_reader(std::io::BufReader::new(file))?;
                ensure!(snapshot.version == 1, tr::history_version());
                Some(snapshot)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok((store, snapshot))
    }

    // A slow background save must not overwrite a newer close/exit snapshot.
    fn commit(&self, revision: u64, snapshot: &Snapshot) -> Result<()> {
        let mut written = self
            .written
            .lock()
            .map_err(|_| anyhow::anyhow!(tr::history_write()))?;
        if revision <= *written {
            return Ok(());
        }
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        {
            let mut output = std::io::BufWriter::new(tmp.as_file_mut());
            serde_json::to_writer(&mut output, snapshot)?;
            output.flush()?;
        }
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path)?;
        *written = revision;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct History {
    store: Option<Arc<Store>>,
    initial: Option<Snapshot>,
    closed: Arc<VecDeque<Tab>>,
    revision: u64,
    timer: Option<Task<()>>,
    pub failed: bool,
}
impl History {
    pub fn rename_table(
        &mut self,
        before: &dbhero_engine::diagram::TableId,
        after: &dbhero_engine::diagram::TableId,
    ) {
        for tab in Arc::make_mut(&mut self.closed) {
            match &mut tab.content {
                Saved::Table { schema, table, .. }
                    if schema == &before.schema && table == &before.name =>
                {
                    if tab.name == format!("{schema}.{table}") {
                        tab.name = format!("{}.{}", after.schema, after.name);
                    }
                    table.clone_from(&after.name);
                }
                Saved::Designer {
                    schema,
                    table: Some(table),
                } if schema == &before.schema && table == &before.name => {
                    if tab.name == format!("{schema}.{table}") {
                        tab.name = format!("{}.{}", after.schema, after.name);
                    }
                    schema.clone_from(&after.schema);
                    table.clone_from(&after.name);
                }
                Saved::Diagram(diagram) => {
                    let default_name = tab.name == diagram.title();
                    diagram.rename_table(before, after);
                    if default_name {
                        tab.name = diagram.title();
                    }
                }
                _ => (),
            }
        }
    }

    pub fn load(source: &Source) -> Self {
        let loaded = profiles::path().and_then(|path| {
            Store::open(
                path.with_file_name("workspaces")
                    .join(format!("{}.json", source_key(source))),
            )
        });
        match loaded {
            Ok((store, initial)) => Self {
                store: Some(Arc::new(store)),
                initial,
                ..Self::default()
            },
            Err(e) => {
                tracing::warn!(
                    error = dbhero_engine::logging::kind(&e),
                    "История вкладок недоступна"
                );
                Self {
                    failed: true,
                    ..Self::default()
                }
            }
        }
    }

    pub fn labels(&self) -> Vec<String> {
        self.closed.iter().map(Tab::label).collect()
    }

    fn remember(&mut self, tab: Tab) {
        let closed = Arc::make_mut(&mut self.closed);
        closed.push_front(tab);
        closed.truncate(MAX_CLOSED);
    }
}

impl Workspace {
    pub(super) fn restore_tabs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.history.initial.take() else {
            return;
        };
        self.history.closed = snapshot.closed;
        let mut open = Vec::new();
        let mut active = 0;
        for (i, tab) in snapshot.open.into_iter().enumerate() {
            if let Some(doc) = tab.restore(self, w, cx) {
                if i == snapshot.active {
                    active = open.len();
                }
                open.push(doc);
            } else {
                self.history.remember(tab);
            }
        }
        if !open.is_empty() {
            self.docs = open;
            self.active = active;
        }
    }

    pub(super) fn record_closed(&mut self, indices: Vec<usize>, cx: &App) {
        for index in indices {
            if let Some(tab) = Tab::capture(&self.docs[index], index, &self.tables, cx) {
                self.history.remember(tab);
            }
        }
    }

    pub(super) fn reopen_tab(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.history.closed.get(index).cloned() else {
            return;
        };
        let Some(mut doc) = tab.restore(self, w, cx) else {
            let _reply = w.prompt(
                PromptLevel::Info,
                tr::table_unavailable(),
                Some(tr::refresh_retry()),
                &[tr::close()],
                cx,
            );
            return;
        };
        Arc::make_mut(&mut self.history.closed).remove(index);
        if let Some(view) = doc.diagram()
            && let Some(i) = self.diagram_index(view.scope())
        {
            return self.activate(i, w, cx);
        }
        if doc.is_monitor()
            && let Some(i) = self.docs.iter().position(Document::is_monitor)
        {
            return self.activate(i, w, cx);
        }
        if let Some(table) = doc.table_index()
            && let Some(i) = self
                .docs
                .iter()
                .position(|d| d.table_index() == Some(table))
        {
            return self.activate(i, w, cx);
        }
        if let Some(c) = doc.sql_mut()
            && let Some(path) = &c.path
            && self.docs.iter().any(
                |d| matches!(&d.content, Content::Sql(other) if other.path.as_ref() == Some(path)),
            )
        {
            // Keep the draft independent of a file already open in another tab.
            c.path = None;
            c.saved.clear();
            c.dirty = c.editor.read(cx).text().len() > 0;
        }
        let split = self.docs.partition_point(|d| d.pinned);
        let pos = if doc.pinned {
            tab.position.min(split)
        } else {
            tab.position.clamp(split, self.docs.len())
        };
        self.docs.insert(pos, doc);
        self.activate(pos, w, cx);
    }

    fn snapshot(&self, cx: &App) -> Snapshot {
        Snapshot {
            version: 1,
            active: self.saved_active(),
            open: self
                .docs
                .iter()
                .enumerate()
                .filter_map(|(i, d)| Tab::capture(d, i, &self.tables, cx))
                .collect(),
            closed: self.history.closed.clone(),
        }
    }

    pub(super) fn save_tabs_later(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.history.store.clone() else {
            return;
        };
        self.history.revision += 1;
        let revision = self.history.revision;
        self.history.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(750))
                .await;
            let Ok(snapshot) = this.read_with(cx, |s, cx| s.snapshot(cx)) else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { store.commit(revision, &snapshot) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Err(e) = &result {
                    tracing::warn!(
                        error = dbhero_engine::logging::kind(e),
                        "Ошибка автосохранения вкладок"
                    );
                }
                if s.history.failed != result.is_err() {
                    s.history.failed = result.is_err();
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn flush_tabs(&mut self, cx: &mut Context<Self>) -> bool {
        self.history.timer = None;
        let Some(store) = &self.history.store else {
            return false;
        };
        self.history.revision += 1;
        let result = store.commit(self.history.revision, &self.snapshot(cx));
        self.history.failed = result.is_err();
        if self.history.failed {
            cx.notify();
        }
        result.is_ok()
    }
}
