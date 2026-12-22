use super::*;
use anyhow::{Context as _, Result, ensure};
use dbhero_core::i18n as tr;
use dbhero_grid::explain::{Plan, mssql};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct Layout {
    database: String,
    #[serde(default)]
    source_key: Option<String>,
    postgres: bool,
    active: usize,
    tabs: Vec<SavedTab>,
}
#[derive(Serialize, Deserialize)]
struct SavedTab {
    pinned: bool,
    document: SavedContent,
}
#[derive(Serialize, Deserialize)]
enum SavedContent {
    Monitor,
    Diagram(crate::diagram::SavedDiagram),
    Sql {
        #[serde(default)]
        schema: Option<String>,
        name: String,
        text: String,
    },
    Table {
        schema: String,
        name: String,
        page: Page,
    },
    Designer {
        schema: String,
        #[serde(default)]
        table: Option<String>,
    },
}

fn read_script(path: &Path, extension: &str) -> Result<String> {
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension)),
        tr::require_extension(extension)
    );
    let sql = fs::read_to_string(path).context(tr::read_sql())?;
    Ok(sql
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(sql))
}

pub(super) fn write_file(
    mut path: PathBuf,
    ext: &str,
    bytes: &[u8],
    original: Option<&str>,
) -> Result<PathBuf> {
    let added = path.extension().is_none();
    if added {
        path.set_extension(ext);
    }
    ensure!(
        path.extension()
            .is_some_and(|x| x.eq_ignore_ascii_case(ext)),
        tr::require_extension(ext)
    );
    if let Some(text) = original {
        ensure!(read_script(&path, ext)? == text, tr::file_changed());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context(tr::choose_folder())?)?;
    tmp.write_all(bytes)?;
    tmp.as_file_mut().sync_all()?;
    if added {
        tmp.persist_noclobber(&path)?;
    } else {
        tmp.persist(&path)?;
    }
    Ok(path)
}

pub(crate) fn report(error: anyhow::Error, w: &mut Window, cx: &mut App) {
    let _reply = w.prompt(
        PromptLevel::Warning,
        tr::file_error(),
        Some(&format!("{error:#}")),
        &[tr::close()],
        cx,
    );
}

impl Workspace {
    pub fn save_sql(
        &mut self,
        id: usize,
        save_as: bool,
        close: Option<documents::CloseRequest>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.docs.iter().find(|d| d.id == id) else {
            return;
        };
        let Content::Sql(c) = &doc.content else {
            return;
        };
        let text = c.editor.read(cx).value().to_string();
        let existing = c.path.clone().filter(|_| !save_as);
        let original = existing.as_ref().map(|_| c.saved.clone());
        let mut name = doc
            .name
            .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        let ext = self.source.dialect().script_extension();
        if !name.to_lowercase().ends_with(&format!(".{ext}")) {
            name.push('.');
            name.push_str(ext);
        }
        let picker = existing
            .is_none()
            .then(|| cx.prompt_for_new_path(Path::new(""), Some(&name)));
        cx.spawn_in(w, async move |this, cx| {
            let path = match picker {
                None => existing,
                Some(dialog) => match dialog.await {
                    Ok(Ok(path)) => path,
                    Ok(Err(e)) => {
                        let _ = cx.update(|w, cx| report(e, w, cx));
                        return;
                    }
                    Err(_) => return,
                },
            };
            let Some(path) = path else { return };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = write_file(path, ext, text.as_bytes(), original.as_deref());
                    result.map(|path| (path, text))
                })
                .await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    match result {
                        Err(e) => report(e, w, cx),
                        Ok((path, text)) => {
                            let Some(doc) = s.docs.iter_mut().find(|d| d.id == id) else {
                                return;
                            };
                            if let Content::Sql(c) = &mut doc.content {
                                if c.path.as_ref() != Some(&path) {
                                    doc.name = path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .to_string();
                                }
                                c.path = Some(path);
                                c.saved = text;
                                c.dirty = c.editor.read(cx).value().as_ref() != c.saved.as_str();
                                if let Some(request) = close
                                    && !c.dirty
                                {
                                    s.continue_close(request, w, cx);
                                }
                                s.save_tabs_later(cx);
                            }
                        }
                    }
                    cx.notify()
                })
            });
        })
        .detach()
    }

    pub fn open_files(&mut self, layout: bool, w: &mut Window, cx: &mut Context<Self>) {
        let ext = self.source.dialect().script_extension();
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: !layout,
            prompt: Some(
                if layout {
                    tr::open_tabs()
                } else {
                    tr::open_sql()
                }
                .into(),
            ),
        });
        cx.spawn_in(w, async move |this, cx| {
            let paths = match dialog.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Err(e)) => {
                    let _ = cx.update(|w, cx| report(e, w, cx));
                    return;
                }
                _ => return,
            };
            for path in paths {
                let result = cx
                    .background_executor()
                    .spawn(async move { Opened::read(path, layout, ext) })
                    .await;
                let _ = cx.update(|w, cx| {
                    this.update(cx, |s, cx| match result {
                        Err(e) => report(e, w, cx),
                        Ok(file) => s.show_file(file, w, cx),
                    })
                });
            }
        })
        .detach();
    }

    fn show_file(&mut self, file: Opened, w: &mut Window, cx: &mut Context<Self>) {
        let doc = match file {
            Opened::Layout(data) => return self.restore(data, w, cx),
            Opened::Plan(path, plan) => {
                if let Some(i) = self
                    .docs
                    .iter()
                    .position(|d| matches!(&d.content,Content::PlanFile(p) if p == &path))
                {
                    // Reopening the same file refreshes its plan after a new capture.
                    let doc = &mut self.docs[i];
                    doc.output.plan = dbhero_grid::explain::Panel {
                        visible: true,
                        context: doc.name.clone(),
                        state: dbhero_grid::explain::PlanState::Ready(plan),
                        ..Default::default()
                    };
                    return self.activate(i, w, cx);
                }
                Document::plan_file(self.allocate_id(), path, plan, w, cx)
            }
            Opened::Sql(path, text) => {
                if let Some(i) = self.docs.iter().position(
                    |d| matches!(&d.content,Content::Sql(c) if c.path.as_ref()==Some(&path)),
                ) {
                    return self.activate(i, w, cx);
                }
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let mut doc =
                    Document::console(self.allocate_id(), name, text, self.source.dialect(), w, cx);
                if let Some(c) = doc.sql_mut() {
                    c.path = Some(path);
                }
                doc
            }
        };
        self.add_doc(doc, w, cx);
    }

    pub fn save_layout(&self, w: &mut Window, cx: &mut Context<Self>) {
        let answer = w.prompt(
            PromptLevel::Info,
            tr::save_tabs_question(),
            Some(tr::save_tabs_warning()),
            &[tr::choose_file(), tr::cancel()],
            cx,
        );
        let layout = Layout {
            database: self.source.label(),
            source_key: Some(history::source_key(&self.source)),
            postgres: self.source.pg(),
            active: self.saved_active(),
            tabs: self
                .docs
                .iter()
                .filter_map(|d| {
                    Some(SavedTab {
                        pinned: d.pinned,
                        document: match &d.content {
                            Content::PlanFile(_) => return None,
                            Content::Monitor(_) => SavedContent::Monitor,
                            Content::Diagram(view) => SavedContent::Diagram(view.snapshot()),
                            Content::Sql(c) => SavedContent::Sql {
                                schema: c.schema.clone(),
                                name: d.name.clone(),
                                text: c.editor.read(cx).value().to_string(),
                            },
                            Content::Table { index, page } => {
                                let table = &self.tables[*index];
                                SavedContent::Table {
                                    schema: table.schema.clone(),
                                    name: table.name.clone(),
                                    page: *page,
                                }
                            }
                            Content::Designer(d) => SavedContent::Designer {
                                schema: d.schema.clone(),
                                table: d.original.as_ref().map(|t| t.name.clone()),
                            },
                        },
                    })
                })
                .collect(),
        };
        cx.spawn_in(w, async move |_, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let Ok(picker) =
                cx.update(|_, cx| cx.prompt_for_new_path(Path::new(""), Some("workspace.dbhero")))
            else {
                return;
            };
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    write_file(path, "dbhero", &serde_json::to_vec_pretty(&layout)?, None)
                })
                .await;
            if let Err(e) = result {
                let _ = cx.update(|w, cx| report(e, w, cx));
            }
        })
        .detach()
    }

    fn restore(&mut self, layout: Layout, w: &mut Window, cx: &mut Context<Self>) {
        if layout.database != self.source.label()
            || layout.postgres != self.source.pg()
            || (layout.source_key.is_none()
                && matches!(self.source, Source::Server(_) | Source::Driver(_)))
            || layout
                .source_key
                .as_ref()
                .is_some_and(|key| key != &history::source_key(&self.source))
        {
            report(anyhow::anyhow!(tr::wrong_database()), w, cx);
            return;
        }
        let mut selected = None;
        let mut missing = 0;
        for (i, saved) in layout.tabs.into_iter().enumerate() {
            let mut doc = match saved.document {
                SavedContent::Diagram(state) => {
                    if let Some(idx) = self.diagram_index(&state.scope) {
                        if i == layout.active {
                            selected = Some(self.docs[idx].id);
                        }
                        continue;
                    }
                    Document::new_diagram(self.allocate_id(), state, w, cx)
                }
                SavedContent::Monitor => {
                    if !self.catalog.monitoring.available() {
                        missing += 1;
                        continue;
                    }
                    if let Some(old) = self.docs.iter().find(|d| d.is_monitor()) {
                        if i == layout.active {
                            selected = Some(old.id)
                        }
                        continue;
                    }
                    Document::monitor(self.allocate_id(), w, cx)
                }
                SavedContent::Sql { name, text, schema } => {
                    let mut doc = Document::console(
                        self.allocate_id(),
                        name,
                        text,
                        self.source.dialect(),
                        w,
                        cx,
                    );
                    if let Some(c) = doc.sql_mut() {
                        c.schema = schema;
                    }
                    doc
                }
                SavedContent::Table { schema, name, page } => {
                    let Some(idx) = self
                        .tables
                        .iter()
                        .position(|t| t.schema == schema && t.name == name)
                    else {
                        missing += 1;
                        continue;
                    };
                    if let Some(old) = self.docs.iter().find(|d| d.table_index() == Some(idx)) {
                        if i == layout.active {
                            selected = Some(old.id);
                        }
                        continue;
                    }
                    let id = self.allocate_id();
                    Document::table(id, idx, &self.tables[idx], page, w, cx)
                }
                SavedContent::Designer { schema, table } => match table {
                    Some(name) => {
                        let target = dbhero_engine::diagram::TableId::new(&schema, &name);
                        if let Some(old) = self.docs.iter().find(|d| {
                            d.designer()
                                .is_some_and(|v| v.original.as_ref() == Some(&target))
                        }) {
                            if i == layout.active {
                                selected = Some(old.id);
                            }
                            continue;
                        }
                        let Some(idx) = self
                            .tables
                            .iter()
                            .position(|t| t.schema == schema && t.name == name && !t.view)
                        else {
                            missing += 1;
                            continue;
                        };
                        let _ = idx;
                        Document::new_designer(
                            self.allocate_id(),
                            self.source.clone(),
                            schema,
                            Some(target),
                            w,
                            cx,
                        )
                    }
                    None => Document::new_designer(
                        self.allocate_id(),
                        self.source.clone(),
                        schema,
                        None,
                        w,
                        cx,
                    ),
                },
            };
            doc.pinned = saved.pinned;
            if i == layout.active {
                selected = Some(doc.id);
            }
            self.docs.push(doc);
        }
        let active = selected.unwrap_or(self.doc().id);
        self.docs.sort_by_key(|d| !d.pinned);
        if let Some(i) = self.docs.iter().position(|d| d.id == active) {
            self.activate(i, w, cx);
        }
        if missing > 0 {
            let _reply = w.prompt(
                PromptLevel::Info,
                tr::partial_restore(),
                Some(&tr::missing_objects(missing)),
                &[tr::close()],
                cx,
            );
        }
    }
}

enum Opened {
    Sql(PathBuf, String),
    Plan(PathBuf, Plan),
    Layout(Layout),
}

impl Opened {
    fn read(path: PathBuf, layout: bool, ext: &str) -> Result<Self> {
        if layout {
            return Ok(Self::Layout(serde_json::from_slice(&fs::read(path)?)?));
        }
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sqlplan"))
        {
            const LIMIT: u64 = 32 * 1024 * 1024;
            let mut bytes = Vec::new();
            fs::File::open(&path)?
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 <= LIMIT, tr::ms_plan_large());
            return Ok(Self::Plan(path, mssql::parse_file(bytes)?));
        }
        let text = read_script(&path, ext)?;
        Ok(Self::Sql(path, text))
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Opened, Page, SavedContent, SavedTab, read_script, write_file};

    const SHOWPLAN: &str = r#"<ShowPlanXML><StmtSimple StatementText="SELECT * FROM sales">
        <QueryPlan CompileTime="1"><Warnings><PlanAffectingConvert Expression="total"/></Warnings>
        <RelOp PhysicalOp="Nested Loops" EstimateRows="10">
        <RelOp PhysicalOp="Index Seek"><Object Schema="[dbo]" Table="[sales]"/></RelOp>
        <RelOp PhysicalOp="Table Scan"/>
        </RelOp></QueryPlan></StmtSimple></ShowPlanXML>"#;

    #[test]
    fn sqlplan_is_a_result_even_in_other_dialects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.SQLPLAN");
        fs::write(&path, format!("\u{feff}{SHOWPLAN}")).unwrap();
        let Opened::Plan(_, plan) = Opened::read(path.clone(), false, "cql").unwrap() else {
            panic!("a plan must not become an executable script");
        };
        assert_eq!(plan.sql, "SELECT * FROM sales");
        assert_eq!(plan.nodes.len(), 3);
        fs::write(&path, "SELECT 1").unwrap();
        assert!(Opened::read(path, false, "sql").is_err());
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn sqlplan_graph_opens_offline_and_keeps_selection_in_tree(cx: &mut gpui::TestAppContext) {
        use crate::{Root, Source, Workspace, catalog};
        use gpui::{AppContext, Modifiers, VisualTestContext, px, size};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.sqlplan");
        fs::write(&path, SHOWPLAN).unwrap();
        cx.update(crate::init_components);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let source = Source::demo();
            let catalog = catalog::Prepared::new(&source, source.catalog().unwrap());
            let view =
                cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
            workspace = Some(view.clone());
            Root::new(view, w, cx)
        });
        cx.simulate_resize(size(px(1350.), px(800.)));
        let view = workspace.unwrap();
        let open = |cx: &mut VisualTestContext| {
            let file = Opened::read(path.clone(), false, "sql").unwrap();
            cx.update(|w, cx| view.update(cx, |s, cx| s.show_file(file, w, cx)));
            cx.run_until_parked();
        };
        let click = |id: &'static str, cx: &mut VisualTestContext| {
            let bounds = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            cx.simulate_click(bounds.center(), Modifiers::none());
            cx.run_until_parked();
        };
        open(cx);
        cx.simulate_keystrokes("secondary-enter");
        view.read_with(cx, |s, _| {
            assert!(s.doc().is_plan_file());
            assert!(s.doc().session_status().is_none());
            assert!(!s.doc().busy());
            assert_eq!(s.saved_active(), 0);
        });
        click("plan-operator-1", cx);
        assert!(cx.debug_bounds("plan-properties").is_some());
        let fields = cx.debug_bounds("plan-attributes").unwrap();
        let estimate = cx.debug_bounds("plan-estimated-rows").unwrap();
        assert!(
            fields.size.width >= px(250.)
                && estimate.size.width >= px(220.)
                && estimate.size.height > px(12.)
                && estimate.size.height <= px(32.),
            "plan details collapsed: {fields:?} {estimate:?}"
        );
        click("plan-tree", cx);
        assert!(cx.debug_bounds("plan-row-1").is_some());
        view.read_with(cx, |s, _| assert_eq!(s.doc().output.plan.selected, Some(1)));
        click("plan-graph", cx);
        click("plan-warnings", cx);
        view.read_with(cx, |s, _| assert_eq!(s.doc().output.plan.selected, Some(0)));
        click("close-plan-properties", cx);
        let before = cx.debug_bounds("plan-operator-0").unwrap().size.width;
        click("plan-zoom-in", cx);
        assert!(cx.debug_bounds("plan-operator-0").unwrap().size.width > before);
        click("plan-fit", cx);
        assert_eq!(
            cx.debug_bounds("plan-operator-0").unwrap().size.width,
            before
        );
        open(cx);
        view.read_with(cx, |s, _| assert_eq!(s.docs.len(), 2));
        cx.simulate_keystrokes("secondary-w");
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            assert!(s.doc().is_sql());
            assert!(s.history.labels().is_empty());
        });
    }

    #[test]
    fn scripts_stay_in_their_source_language() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dbhero_editor::Dialect::Cassandra.script_extension();
        let path = write_file(dir.path().join("notes"), ext, b"USE shop;", None).unwrap();
        assert_eq!(path.extension().unwrap(), "cql");
        assert_eq!(read_script(&path, ext).unwrap(), "USE shop;");
        assert!(read_script(&path, "sql").is_err());
    }
    use std::fs;

    #[test]
    fn sql_utf8_save_and_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_file(
            dir.path().join("отчёт"),
            "sql",
            "SELECT 'Тула';".as_bytes(),
            None,
        )
        .unwrap();
        assert_eq!(path.extension().unwrap(), "sql");
        let text = read_script(&path, "sql").unwrap();
        assert_eq!(text, "SELECT 'Тула';");
        write_file(path.clone(), "sql", b"SELECT 2;", Some(&text)).unwrap();
        assert!(write_file(path.clone(), "sql", b"SELECT 3;", Some(&text)).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "SELECT 2;");
    }

    #[test]
    fn legacy_dialect_cannot_override_the_source() {
        let old = r#"{"Sql":{"name":"x","text":"SELECT 1","dialect":"Ms"}}"#;
        let saved: SavedContent = serde_json::from_str(old).unwrap();
        assert!(matches!(saved, SavedContent::Sql { schema: None, .. }));
        assert!(!serde_json::to_string(&saved).unwrap().contains("dialect"));
    }

    #[test]
    fn layout_roundtrip_preserves_schema_and_sql() {
        let layout = Layout {
            active: 1,
            source_key: None,
            postgres: true,
            database: "shop".into(),
            tabs: vec![
                SavedTab {
                    pinned: true,
                    document: SavedContent::Table {
                        schema: "archive".into(),
                        name: "orders".into(),
                        page: Page::Structure,
                    },
                },
                SavedTab {
                    pinned: false,
                    document: SavedContent::Sql {
                        schema: Some("archive".into()),
                        name: "Март".into(),
                        text: "SELECT 42;".into(),
                    },
                },
            ],
        };
        let json = serde_json::to_string(&layout).unwrap();
        let restored: Layout = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.active, 1);
        assert!(restored.tabs[0].pinned);
        assert!(
            matches!(&restored.tabs[0].document,SavedContent::Table{schema,name,page:Page::Structure} if schema=="archive" && name=="orders")
        );
        assert!(
            matches!(&restored.tabs[1].document,SavedContent::Sql{name,text,schema:Some(ns)} if ns=="archive" && name=="Март" && text=="SELECT 42;")
        );
    }

    #[test]
    fn designer_tabs_roundtrip_with_existing_and_new_tables() {
        let existing: SavedContent =
            serde_json::from_str(r#"{"Designer":{"schema":"app","table":"items"}}"#).unwrap();
        assert!(matches!(
            &existing,
            SavedContent::Designer { schema, table: Some(table) } if schema == "app" && table == "items"
        ));
        let fresh: SavedContent = serde_json::from_str(r#"{"Designer":{"schema":"app"}}"#).unwrap();
        assert!(matches!(
            &fresh,
            SavedContent::Designer { schema, table: None } if schema == "app"
        ));
        let json = serde_json::to_string(&existing).unwrap();
        assert_eq!(json, r#"{"Designer":{"schema":"app","table":"items"}}"#);
    }
}
