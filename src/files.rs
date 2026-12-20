use super::*;
use anyhow::{Context as _, Result, ensure};
use dbhero_core::i18n as tr;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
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
        cx.spawn_in(w,async move|this,cx|{
            let paths=match dialog.await{
                Ok(Ok(Some(paths)))=>paths,
                Ok(Err(e))=>{let _=cx.update(|w,cx|report(e,w,cx));return},
                _=>return,
            };
            for path in paths{
                let result=cx.background_executor().spawn(async move{
                    if layout {
                        let data:Layout=serde_json::from_slice(&fs::read(path)?)?;
                        Ok::<_,anyhow::Error>(Opened::Layout(data))
                    } else {
                        let text=read_script(&path,ext)?;
                        Ok(Opened::Sql(path,text))
                    }
                }).await;
                let _=cx.update(|w,cx|this.update(cx,|s,cx|{
                    match result{
                        Err(e)=>report(e,w,cx),
                        Ok(Opened::Layout(data))=>s.restore(data,w,cx),
                        Ok(Opened::Sql(path,text))=>{
                            if let Some(i)=s.docs.iter().position(|d|matches!(&d.content,Content::Sql(c) if c.path.as_ref()==Some(&path))){
                                s.activate(i,w,cx);
                                return;
                            }
                            let name=path.file_name().unwrap_or_default().to_string_lossy().to_string();
                            let mut doc=Document::console(s.allocate_id(),name,text,s.source.dialect(),w,cx);
                            if let Some(c)=doc.sql_mut(){c.path=Some(path);}
                            s.add_doc(doc,w,cx)
                        }
                    }
                }));
            }
        }).detach();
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
            active: self.active,
            tabs: self
                .docs
                .iter()
                .map(|d| SavedTab {
                    pinned: d.pinned,
                    document: match &d.content {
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
                    },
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
    Layout(Layout),
}

#[cfg(test)]
mod tests {
    use super::{Layout, Page, SavedContent, SavedTab, read_script, write_file};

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
}
