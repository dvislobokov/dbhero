//! An ER diagram belongs to its workspace. Tab files contain its scope and
//! user-arranged coordinates only. The catalog is read again on first use.
use super::*;
use dbhero_core::i18n as tr;
use dbhero_engine::diagram::{self as model, Graph, Scope, TableId};
use gpui_component::input::InputEvent;
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

pub(crate) mod draft;
mod form;
mod interactions;
mod layout;
mod paint;
mod scene;
mod svg;
#[cfg(test)]
mod tests;
mod types;
mod view;

use form::Form;
use interactions::Linking;
use layout::{Pt, Rect};
use scene::{Camera, Hit, Scene};

fn existing_tables(tables: &[Table]) -> Vec<(String, String)> {
    tables
        .iter()
        .filter(|t| !t.view)
        .map(|t| (t.schema.clone(), t.name.clone()))
        .collect()
}

/// DDL for the draft model, or a user-facing reason why it cannot be built.
fn model_sql(
    dialect: dbhero_editor::Dialect,
    existing: &[(String, String)],
    state: &SavedDiagram,
    catalog: &Graph,
) -> (String, Option<String>) {
    if state.draft.is_empty() {
        return (String::new(), None);
    }
    match draft::build(&state.draft, dialect, catalog, existing) {
        Ok(built) => (built.sql, None),
        Err(message) => (String::new(), Some(message)),
    }
}

fn in_scope(dialect: dbhero_editor::Dialect, scope: &Scope, t: &Table) -> bool {
    !t.view
        && match scope {
            Scope::Database => match dialect {
                dbhero_editor::Dialect::Pg => {
                    !t.schema.starts_with("pg_") && t.schema != "information_schema"
                }
                dbhero_editor::Dialect::Ms => {
                    !matches!(t.schema.as_str(), "sys" | "INFORMATION_SCHEMA")
                }
                _ => true,
            },
            Scope::Schema(s) => &t.schema == s,
            Scope::Table(_) => true,
        }
}

fn edge_label(graph: &Graph, e: &model::Edge) -> String {
    let columns = |idx: usize, child: bool| {
        let id = &graph.nodes[idx].id;
        let fields = e
            .columns
            .iter()
            .map(|(from, to)| if child { from.as_str() } else { to.as_str() })
            .collect::<Vec<_>>()
            .join(", ");
        format!("{}.{} ({fields})", id.schema, id.name)
    };
    let left = if e.unique { "0..1" } else { "0..*" };
    let right = if e.optional { "0..1" } else { "1" };
    let body = format!(
        "{}  {left} → {right}  {}",
        columns(e.from, true),
        columns(e.to, false)
    );
    if e.name.is_empty() {
        body
    } else {
        format!("{} · {body}", e.name)
    }
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedDiagram {
    pub scope: Scope,
    keys_only: bool,
    positions: Vec<(TableId, Pt)>,
    expanded: Vec<TableId>,
    pub draft: draft::Draft,
}
impl SavedDiagram {
    pub fn rename_table(&mut self, before: &TableId, after: &TableId) {
        if let Scope::Table(id) = &mut self.scope
            && id == before
        {
            id.clone_from(after);
        }
        for id in self
            .positions
            .iter_mut()
            .map(|(id, _)| id)
            .chain(&mut self.expanded)
        {
            if id == before {
                id.clone_from(after);
            }
        }
    }

    pub fn title(&self) -> String {
        match &self.scope {
            Scope::Database => tr::er_diagram().to_string(),
            Scope::Schema(s) => format!("ER · {s}"),
            Scope::Table(t) => format!("ER · {}.{}", t.schema, t.name),
        }
    }
}

pub struct Diagram {
    state: SavedDiagram,
    scene: Option<Rc<RefCell<Scene>>>,
    camera: Rc<Cell<Camera>>,
    pub focus: FocusHandle,
    search: Entity<InputState>,
    matches: Rc<[Hit]>,
    outside: Option<TableId>,
    match_index: usize,
    selected: Option<Hit>,
    hover: Option<Hit>,
    drag: Option<interactions::Drag>,
    linking: Linking,
    form: Option<Form>,
    type_catalog: Option<types::Catalog>,
    inspector_scroll: ScrollHandle,
    sql_input: Entity<InputState>,
    sql: String,
    sql_error: Option<String>,
    creating: bool,
    show_sql: bool,
    revision: Option<usize>,
    pending: Option<Task<()>>,
    error: Option<String>,
    notice: Option<String>,
    saving: bool,
}
impl Diagram {
    pub fn rename_table(&mut self, before: &TableId, after: &TableId) -> String {
        self.state.rename_table(before, after);
        self.pending = None;
        self.revision = None;
        self.state.title()
    }

    pub fn snapshot(&self) -> SavedDiagram {
        self.state.clone()
    }
    pub fn scope(&self) -> &Scope {
        &self.state.scope
    }

    pub fn localize(&self, w: &mut Window, cx: &mut App) -> String {
        self.search
            .update(cx, |field, cx| field.set_placeholder(tr::er_find(), w, cx));
        self.state.title()
    }

    fn set_scene(&mut self, scene: Scene, cx: &App) {
        let initial = self.scene.is_none();
        let mut draft_selected = None;
        let selected = self.selected.and_then(|hit| {
            let idx = hit.table()?;
            let old = self.scene.as_ref()?.borrow();
            if let Some(draft) = old.draft_index(idx) {
                draft_selected = Some(draft);
                return None;
            }
            Some(old.graph.nodes.get(idx)?.id.clone())
        });
        let preferred = selected.as_ref().or_else(|| {
            if let Scope::Table(id) = self.scope() {
                Some(id)
            } else {
                None
            }
        });
        if !self
            .scene
            .as_ref()
            .is_some_and(|rc| Arc::ptr_eq(&rc.borrow().graph, &scene.graph))
        {
            self.selected = if let Some(draft) = draft_selected {
                let node = scene.catalog_nodes + draft;
                (scene.is_draft(node) && node < scene.graph.nodes.len()).then_some(Hit::Table(node))
            } else {
                preferred
                    .and_then(|id| scene.graph.nodes.iter().position(|t| t.id == *id))
                    .map(Hit::Table)
            };
        }
        self.scene = Some(Rc::new(RefCell::new(scene)));
        self.hover = None;
        self.drag = None;
        self.error = None;
        self.update_search(cx, false);
        if initial {
            self.fit();
        }
    }
    fn fit(&self) {
        let mut cam = self.camera.get();
        cam.auto_fit = true;
        self.camera.set(cam);
    }
    fn update_search(&mut self, cx: &App, select: bool) {
        self.outside = None;
        let search = self.search.read(cx).value();
        let previous = self.matches.get(self.match_index).copied();
        self.matches = self
            .scene
            .as_ref()
            .map(|rc| rc.borrow().find(search.trim()))
            .unwrap_or_default()
            .into();
        self.match_index = if select {
            0
        } else {
            self.matches
                .iter()
                .position(|m| Some(*m) == previous)
                .unwrap_or_default()
        };
        if select {
            if self.matches.is_empty() && self.selected == previous {
                self.selected = None;
            }
            self.focus_match();
        }
    }
    fn focus_match(&mut self) {
        if let Some(&hit) = self.matches.get(self.match_index)
            && let Some(idx) = hit.table()
            && let Some(rc) = &self.scene
        {
            self.hover = None;
            self.notice = None;
            self.selected = Some(hit);
            let mut cam = self.camera.get();
            let scene = rc.borrow();
            let mut r = scene.nodes[idx];
            if let Hit::Column(_, column) = hit {
                r.y += scene.cards[idx].row_y(Some(column));
                r.h = 0.;
            }
            cam.center_on(r);
            self.camera.set(cam);
        }
    }
    fn step(&mut self, prev: bool) {
        let count = self.matches.len();
        if count > 0 {
            self.match_index = (self.match_index + if prev { count - 1 } else { 1 }) % count;
            self.focus_match();
        }
    }
    fn select_draft(&mut self, table: u64) {
        if let Some(scene) = &self.scene
            && let Some(index) = self.state.draft.tables.iter().position(|t| t.id == table)
        {
            let node = scene.borrow().catalog_nodes + index;
            self.selected = Some(Hit::Table(node));
        }
        self.form = None;
    }
}

impl Document {
    pub fn diagram(&self) -> Option<&Diagram> {
        if let Content::Diagram(d) = &self.content {
            Some(d)
        } else {
            None
        }
    }
    fn diagram_mut(&mut self) -> Option<&mut Diagram> {
        if let Content::Diagram(d) = &mut self.content {
            Some(d)
        } else {
            None
        }
    }
    pub fn new_diagram(
        id: usize,
        mut state: SavedDiagram,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        state
            .positions
            .retain(|(_, (x, y))| x.abs() < 1_000_000. && y.abs() < 1_000_000.);
        state.positions.truncate(model::MAX_TABLES);
        state.expanded.truncate(model::MAX_TABLES);
        let name = state.title();
        let search = input(tr::er_find(), "", w, cx);
        cx.subscribe_in(&search, w, move |s, input, event: &InputEvent, w, cx| {
            if s.doc().id != id {
                return;
            }
            let Some(view) = s.doc_mut().diagram_mut() else {
                return;
            };
            match event {
                InputEvent::Change => {
                    view.update_search(cx, true);
                    let query = input.read(cx).value();
                    let query = query.trim();
                    if !query.is_empty()
                        && view.matches.is_empty()
                        && view
                            .scene
                            .as_ref()
                            .is_some_and(|rc| rc.borrow().graph.truncated)
                    {
                        let scope = view.scope().clone();
                        // Names already in the object tree can be opened even
                        // beyond the graph cap. Never query the server on typing.
                        let lookup = query.rsplit_once('.');
                        let dialect = s.source.dialect();
                        let target = s
                            .tables
                            .iter()
                            .find(|t| {
                                in_scope(dialect, &scope, t)
                                    && (query.eq_ignore_ascii_case(&t.name)
                                        || lookup.is_some_and(|(schema, name)| {
                                            schema.eq_ignore_ascii_case(&t.schema)
                                                && name.eq_ignore_ascii_case(&t.name)
                                        }))
                            })
                            .map(|t| TableId::new(&t.schema, &t.name));
                        s.doc_mut().diagram_mut().unwrap().outside = target;
                    }
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(target) = view.outside.clone() {
                        s.open_diagram(Scope::Table(target), w, cx);
                    } else {
                        view.step(false)
                    }
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        let sql_input = cx.new(|cx| {
            InputState::new(w, cx)
                .code_editor("sql")
                .line_number(true)
                .soft_wrap(true)
                .rows(6)
                .default_value("")
        });
        let d = Diagram {
            state,
            scene: None,
            camera: Default::default(),
            focus: cx.focus_handle(),
            search,
            matches: Rc::default(),
            outside: None,
            match_index: 0,
            selected: None,
            hover: None,
            drag: None,
            linking: Linking::Off,
            form: None,
            type_catalog: None,
            inspector_scroll: ScrollHandle::new(),
            sql_input,
            sql: String::new(),
            sql_error: None,
            creating: false,
            show_sql: false,
            revision: None,
            pending: None,
            error: None,
            notice: None,
            saving: false,
        };
        Self {
            id,
            name,
            pinned: false,
            content: Content::Diagram(Box::new(d)),
            output: dbhero_grid::Output::new(w, cx),
            job: None,
            member_focus: None,
            scroll_to_member: Default::default(),
            structure_scroll: ScrollHandle::new(),
        }
    }
}
impl Workspace {
    pub fn diagram_index(&self, scope: &Scope) -> Option<usize> {
        self.docs
            .iter()
            .position(|d| d.diagram().is_some_and(|v| v.scope() == scope))
    }
    pub fn open_diagram(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.diagram_index(&scope) {
            self.activate(i, w, cx);
        } else {
            let doc = Document::new_diagram(
                self.allocate_id(),
                SavedDiagram {
                    scope,
                    ..Default::default()
                },
                w,
                cx,
            );
            self.add_doc(doc, w, cx);
        }
    }
    pub fn table_diagram(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tables.get(i).filter(|t| !t.view) {
            self.open_diagram(Scope::Table(TableId::new(&t.schema, &t.name)), w, cx)
        }
    }
    pub fn refresh_diagram(&mut self, cx: &mut Context<Self>) {
        if self.doc().diagram().is_some_and(|d| d.pending.is_none()) {
            self.refresh_catalog(cx);
            cx.notify();
        }
    }
    pub fn resume_diagram(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.doc().diagram() else {
            return;
        };
        let revision = self.catalog.revision;
        if view.revision == Some(revision) {
            return;
        }
        let state = view.snapshot();
        let source = self.source.clone();
        let id = self.doc().id;
        let dialect = source.dialect();
        let tables: Vec<_> = self
            .tables
            .iter()
            .filter(|t| in_scope(dialect, &state.scope, t))
            .take(if matches!(state.scope, Scope::Table(_)) {
                usize::MAX
            } else {
                model::MAX_TABLES + 1
            })
            .map(|t| TableId::new(&t.schema, &t.name))
            .collect();
        let task = cx.background_executor().spawn(async move {
            model::load(&source, &state.scope, &tables)
                .map(|graph| Scene::new(Arc::new(graph), &state))
                .map_err(|e| format!("{e:#}"))
        });
        let d = self.doc_mut().diagram_mut().unwrap();
        d.revision = Some(revision);
        d.type_catalog = None;
        d.error = None;
        d.notice = None;
        d.pending = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                let current = v.catalog.revision;
                let dialect = v.source.dialect();
                let existing = existing_tables(&v.tables);
                let Some(d) = v
                    .docs
                    .iter_mut()
                    .find(|doc| doc.id == id)
                    .and_then(Document::diagram_mut)
                else {
                    return;
                };
                if d.revision != Some(revision) {
                    return;
                }
                d.pending = None;
                if current != revision {
                    return;
                }
                match result {
                    Ok(scene) => {
                        let catalog = scene.catalog.clone();
                        d.set_scene(scene, cx);
                        let (sql, error) = model_sql(dialect, &existing, &d.state, &catalog);
                        d.sql = sql;
                        d.sql_error = error;
                    }
                    Err(message) => {
                        d.error = Some(message);
                        d.scene = None;
                    }
                }
                cx.notify()
            });
        }));
        cx.notify();
    }
}
