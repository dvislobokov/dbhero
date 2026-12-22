//! Tab-based table designer: edits an existing table through `alter::Draft`
//! or designs a new one through `create::Design`. The preview and the write
//! path are rendered from the same typed model.
use crate::Workspace;
use crate::documents::Content;
use dbhero_core::Dialect;
use dbhero_core::i18n as tr;
use dbhero_engine::{
    Source, alter,
    create::{self, Design, Options},
    diagram::TableId,
};
use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt,
    input::{InputEvent, InputState},
    notification::Notification,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Columns,
    Indexes,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cell {
    TableName,
    ColumnName(usize),
    ColumnType(usize),
    ColumnDefault(usize),
    ColumnComment(usize),
    IndexName(usize),
}

pub(crate) struct Bound {
    pub input: Entity<InputState>,
    _sub: Subscription,
}

pub(crate) struct ColumnRow {
    pub id: usize,
    pub name: Bound,
    pub data_type: Bound,
    pub default: Bound,
    pub comment: Option<Bound>,
}

pub(crate) struct IndexRow {
    pub id: usize,
    pub name: Bound,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Model {
    Alter(alter::Draft),
    New(Design),
}

pub(crate) enum Loaded {
    Alter(alter::Draft),
    New { options: Options, design: Design },
}

pub(crate) enum Applied {
    Alter { before: TableId, after: TableId },
    New(TableId),
}

pub(crate) struct TableDesigner {
    pub doc_id: usize,
    pub source: Source,
    pub schema: String,
    /// The catalog table this tab edits. `None` for a new table.
    pub original: Option<TableId>,
    pub model: Option<Model>,
    initial: Option<Model>,
    pub options: Option<Options>,
    loading: Option<Task<()>>,
    pub loading_error: Option<String>,
    pub section: Section,
    pub rows: Vec<ColumnRow>,
    pub row_scroll: ScrollHandle,
    pub column_scroll: ScrollHandle,
    pub index_scroll: ScrollHandle,
    pub index_rows: Vec<IndexRow>,
    /// Column positions in each index. Existing indexes keep their catalog
    /// definition; new indexes follow renames through these positions.
    pub index_fields: Vec<Vec<usize>>,
    pub primary: Vec<bool>,
    pub table_name: Option<Bound>,
    next_row: usize,
    pub preview: Entity<InputState>,
    pub preview_collapsed: bool,
    pub warnings_expanded: bool,
    pub preview_sql: String,
    pub preview_error: Option<String>,
    pub warnings: Vec<String>,
    pub destructive: bool,
    pub changes: usize,
    pub applying: bool,
    pub error: Option<String>,
    pub copied: bool,
    pending_highlight: Option<Task<()>>,
}

impl TableDesigner {
    pub(crate) fn new(
        doc_id: usize,
        source: Source,
        schema: String,
        original: Option<TableId>,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let preview = cx.new(|cx| {
            InputState::new(w, cx)
                .code_editor("sql")
                .line_number(true)
                .soft_wrap(true)
                .rows(5)
                .default_value("")
        });
        let mut designer = Self {
            doc_id,
            source,
            schema,
            original,
            model: None,
            initial: None,
            options: None,
            loading: None,
            loading_error: None,
            section: Section::Columns,
            rows: Vec::new(),
            row_scroll: ScrollHandle::new(),
            column_scroll: ScrollHandle::new(),
            index_scroll: ScrollHandle::new(),
            index_rows: Vec::new(),
            index_fields: Vec::new(),
            primary: Vec::new(),
            table_name: None,
            next_row: 0,
            preview,
            preview_collapsed: false,
            warnings_expanded: false,
            preview_sql: String::new(),
            preview_error: None,
            warnings: Vec::new(),
            destructive: false,
            changes: 0,
            applying: false,
            error: None,
            copied: false,
            pending_highlight: None,
        };
        designer.load(w, cx);
        designer
    }

    fn load(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        self.loading_error = None;
        let source = self.source.clone();
        let schema = self.schema.clone();
        let original = self.original.clone();
        let doc_id = self.doc_id;
        let task = cx.background_executor().spawn(async move {
            match original {
                Some(id) => alter::Draft::load(&source, &id)
                    .map(Loaded::Alter)
                    .map_err(|e| format!("{e:#}")),
                None => {
                    let options = Options::load(&source, &schema).map_err(|e| format!("{e:#}"))?;
                    let design = Design {
                        dialect: source.dialect(),
                        schema,
                        ..Default::default()
                    };
                    Ok(Loaded::New { options, design })
                }
            }
        });
        self.loading = Some(cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |workspace, cx| {
                    workspace.designer_loaded(doc_id, result, w, cx)
                })
            });
        }));
        cx.notify();
    }

    fn install(&mut self, loaded: Loaded, w: &mut Window, cx: &mut Context<Workspace>) {
        match loaded {
            Loaded::Alter(draft) => {
                self.options = None;
                let model = Model::Alter(draft);
                self.initial = Some(model.clone());
                self.model = Some(model);
            }
            Loaded::New { options, design } => {
                self.options = Some(options);
                let model = Model::New(design);
                self.initial = Some(model.clone());
                self.model = Some(model);
            }
        }
        self.rebuild_rows(w, cx);
        self.update_preview(w, cx);
    }

    /// Reload the structure from the database after a schema change or an
    /// external rename.
    pub(crate) fn reset(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        self.model = None;
        self.initial = None;
        self.options = None;
        self.rows.clear();
        self.index_rows.clear();
        self.index_fields.clear();
        self.primary.clear();
        self.table_name = None;
        self.preview_sql.clear();
        self.preview_error = None;
        self.warnings.clear();
        self.warnings_expanded = false;
        self.destructive = false;
        self.changes = 0;
        self.error = None;
        self.applying = false;
        self.loading_error = None;
        self.load(w, cx);
    }

    pub(crate) fn retry(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        self.reset(w, cx);
    }

    fn row_id(&mut self) -> usize {
        self.next_row += 1;
        self.next_row
    }

    fn rebuild_rows(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        self.rows.clear();
        self.index_rows.clear();
        self.index_fields.clear();
        self.primary.clear();
        self.table_name = None;
        let doc_id = self.doc_id;
        let Some(model) = self.model.clone() else {
            return;
        };
        match model {
            Model::Alter(draft) => {
                self.table_name = Some(bind_text(
                    Cell::TableName,
                    doc_id,
                    tr::designer_table_name(),
                    &draft.name,
                    w,
                    cx,
                ));
                for (i, c) in draft.columns.iter().enumerate() {
                    let id = self.row_id();
                    self.rows.push(ColumnRow {
                        id,
                        name: bind_text(
                            Cell::ColumnName(i),
                            doc_id,
                            tr::designer_name(),
                            &c.name,
                            w,
                            cx,
                        ),
                        data_type: bind_text(
                            Cell::ColumnType(i),
                            doc_id,
                            tr::designer_type(),
                            &c.data_type,
                            w,
                            cx,
                        ),
                        default: bind_text(
                            Cell::ColumnDefault(i),
                            doc_id,
                            tr::designer_default(),
                            &c.default,
                            w,
                            cx,
                        ),
                        comment: None,
                    });
                }
                for (i, idx) in draft.indexes.iter().enumerate() {
                    let id = self.row_id();
                    self.index_rows.push(IndexRow {
                        id,
                        name: bind_text(
                            Cell::IndexName(i),
                            doc_id,
                            tr::designer_name(),
                            &idx.name,
                            w,
                            cx,
                        ),
                    });
                    self.index_fields.push(Vec::new());
                }
            }
            Model::New(design) => {
                self.table_name = Some(bind_text(
                    Cell::TableName,
                    doc_id,
                    tr::designer_table_name(),
                    &design.name,
                    w,
                    cx,
                ));
                let primary = design
                    .keys
                    .iter()
                    .find(|k| k.primary)
                    .map(|k| k.columns.clone())
                    .unwrap_or_default();
                for (i, c) in design.columns.iter().enumerate() {
                    let id = self.row_id();
                    self.rows.push(ColumnRow {
                        id,
                        name: bind_text(
                            Cell::ColumnName(i),
                            doc_id,
                            tr::designer_name(),
                            &c.name,
                            w,
                            cx,
                        ),
                        data_type: bind_text(
                            Cell::ColumnType(i),
                            doc_id,
                            tr::designer_type(),
                            &c.data_type,
                            w,
                            cx,
                        ),
                        default: bind_text(
                            Cell::ColumnDefault(i),
                            doc_id,
                            tr::designer_default(),
                            &c.default,
                            w,
                            cx,
                        ),
                        comment: Some(bind_text(
                            Cell::ColumnComment(i),
                            doc_id,
                            tr::designer_comment(),
                            &c.comment,
                            w,
                            cx,
                        )),
                    });
                    self.primary.push(primary.contains(&c.name));
                }
                for (i, idx) in design.indexes.iter().enumerate() {
                    let id = self.row_id();
                    self.index_rows.push(IndexRow {
                        id,
                        name: bind_text(
                            Cell::IndexName(i),
                            doc_id,
                            tr::designer_name(),
                            &idx.name,
                            w,
                            cx,
                        ),
                    });
                    let fields = idx
                        .columns
                        .iter()
                        .filter_map(|name| design.columns.iter().position(|c| &c.name == name))
                        .collect();
                    self.index_fields.push(fields);
                }
            }
        }
    }

    pub(crate) fn is_new(&self) -> bool {
        matches!(self.model, Some(Model::New(_)))
    }

    pub(crate) fn can_create(&self) -> bool {
        self.options.as_ref().is_some_and(|o| o.can_create)
    }

    pub(crate) fn can_alter(&self) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d.original.can_alter,
            Some(Model::New(_)) => self.can_create(),
            None => false,
        }
    }

    pub(crate) fn can_index(&self) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d.original.can_index,
            Some(Model::New(_)) => self.can_create(),
            None => false,
        }
    }

    pub(crate) fn can_primary(&self) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d.original.can_primary,
            Some(Model::New(_)) => self.can_create(),
            None => false,
        }
    }

    pub(crate) fn can_rename_table(&self) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d.original.can_rename,
            Some(Model::New(_)) => self.can_create(),
            None => false,
        }
    }

    pub(crate) fn read_only(&self) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => {
                !d.original.can_alter && !d.original.can_index && !d.original.can_rename
            }
            Some(Model::New(_)) => !self.can_create(),
            None => false,
        }
    }

    /// Some properties are protected by dependencies, privileges or database
    /// restrictions.
    pub(crate) fn locked(&self) -> bool {
        let Some(Model::Alter(d)) = &self.model else {
            return false;
        };
        d.columns.iter().any(|c| {
            c.original.is_some() && !(c.can_rename && c.can_modify && c.can_default && c.can_drop)
        }) || d
            .indexes
            .iter()
            .any(|idx| idx.original.is_some() && !idx.can_drop)
    }

    pub(crate) fn column_can_type(&self, i: usize) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d
                .columns
                .get(i)
                .is_some_and(|c| c.original.is_none() || c.can_modify),
            Some(Model::New(d)) => d.columns.get(i).is_some(),
            None => false,
        }
    }

    pub(crate) fn column_can_not_null(&self, i: usize) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d
                .columns
                .get(i)
                .is_some_and(|c| c.original.is_none() || c.can_modify),
            Some(Model::New(d)) => d.columns.get(i).is_some(),
            None => false,
        }
    }

    pub(crate) fn column_can_drop(&self, i: usize) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d
                .columns
                .get(i)
                .is_some_and(|c| c.original.is_none() || c.can_drop),
            Some(Model::New(d)) => d.columns.get(i).is_some(),
            None => false,
        }
    }

    pub(crate) fn index_editable(&self, i: usize) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d.indexes.get(i).is_some_and(|idx| idx.original.is_none()),
            Some(Model::New(d)) => d.indexes.get(i).is_some(),
            None => false,
        }
    }

    pub(crate) fn index_can_drop(&self, i: usize) -> bool {
        match &self.model {
            Some(Model::Alter(d)) => d
                .indexes
                .get(i)
                .is_some_and(|idx| idx.original.is_none() || idx.can_drop),
            Some(Model::New(d)) => d.indexes.get(i).is_some(),
            None => false,
        }
    }

    pub(crate) fn types(&self) -> Vec<String> {
        match &self.model {
            Some(Model::Alter(d)) => d.types().iter().map(|s| (*s).to_owned()).collect(),
            Some(Model::New(d)) => {
                if let Some(options) = &self.options
                    && !options.types.is_empty()
                {
                    return options.types.clone();
                }
                alter::types(d.dialect)
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect()
            }
            None => Vec::new(),
        }
    }

    fn sync_indexes(&mut self) {
        let Some(model) = &mut self.model else {
            return;
        };
        match model {
            Model::Alter(d) => {
                for (index, fields) in d.indexes.iter_mut().zip(&self.index_fields) {
                    if index.original.is_none() {
                        index.columns = fields
                            .iter()
                            .filter_map(|&i| d.columns.get(i).map(|c| c.name.clone()))
                            .collect();
                    }
                }
            }
            Model::New(d) => {
                for (index, fields) in d.indexes.iter_mut().zip(&self.index_fields) {
                    index.columns = fields
                        .iter()
                        .filter_map(|&i| d.columns.get(i).map(|c| c.name.clone()))
                        .collect();
                }
            }
        }
    }

    fn sync_new_keys(&mut self) {
        let Some(Model::New(d)) = &mut self.model else {
            return;
        };
        let names: Vec<String> = d
            .columns
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                self.primary.get(*i).copied().unwrap_or(false) && !c.name.trim().is_empty()
            })
            .map(|(_, c)| c.name.clone())
            .collect();
        let mut found = false;
        d.keys.retain_mut(|k| {
            if !k.primary {
                return true;
            }
            if names.is_empty() {
                return false;
            }
            k.columns = names.clone();
            found = true;
            true
        });
        if !found && !names.is_empty() {
            d.keys.push(create::Key {
                primary: true,
                columns: names,
                ..Default::default()
            });
        }
    }

    pub(crate) fn set_text(
        &mut self,
        cell: Cell,
        value: String,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(model) = &mut self.model else {
            return;
        };
        match (model, cell) {
            (Model::Alter(d), Cell::TableName) => {
                if d.original.can_rename {
                    d.name = value;
                }
            }
            (Model::New(d), Cell::TableName) => d.name = value,
            (Model::Alter(d), Cell::ColumnName(i)) => {
                if let Some(c) = d.columns.get_mut(i)
                    && (c.original.is_none() || c.can_rename)
                {
                    c.name = value;
                }
            }
            (Model::New(d), Cell::ColumnName(i)) => {
                if let Some(c) = d.columns.get_mut(i) {
                    c.name = value;
                }
            }
            (Model::Alter(d), Cell::ColumnType(i)) => {
                if let Some(c) = d.columns.get_mut(i)
                    && (c.original.is_none() || c.can_modify)
                {
                    c.data_type = value;
                }
            }
            (Model::New(d), Cell::ColumnType(i)) => {
                if let Some(c) = d.columns.get_mut(i) {
                    c.data_type = value;
                }
            }
            (Model::Alter(d), Cell::ColumnDefault(i)) => {
                if let Some(c) = d.columns.get_mut(i)
                    && (c.original.is_none() || c.can_default)
                {
                    c.default = value;
                }
            }
            (Model::New(d), Cell::ColumnDefault(i)) => {
                if let Some(c) = d.columns.get_mut(i) {
                    c.default = value;
                }
            }
            (Model::New(d), Cell::ColumnComment(i)) => {
                if let Some(c) = d.columns.get_mut(i) {
                    c.comment = value;
                }
            }
            (Model::Alter(d), Cell::IndexName(i)) => {
                if let Some(idx) = d.indexes.get_mut(i)
                    && idx.original.is_none()
                {
                    idx.name = value;
                }
            }
            (Model::New(d), Cell::IndexName(i)) => {
                if let Some(idx) = d.indexes.get_mut(i) {
                    idx.name = value;
                }
            }
            _ => return,
        }
        match cell {
            Cell::ColumnName(_) => {
                self.sync_indexes();
                self.sync_new_keys();
            }
            Cell::ColumnType(_)
            | Cell::ColumnDefault(_)
            | Cell::ColumnComment(_)
            | Cell::TableName
            | Cell::IndexName(_) => {}
        }
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn set_type(
        &mut self,
        i: usize,
        data_type: String,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let allowed = self.column_can_type(i);
        if !allowed {
            return;
        }
        if let Some(model) = &mut self.model {
            match model {
                Model::Alter(d) => {
                    if let Some(c) = d.columns.get_mut(i) {
                        c.data_type = data_type.clone();
                    }
                }
                Model::New(d) => {
                    if let Some(c) = d.columns.get_mut(i) {
                        c.data_type = data_type.clone();
                    }
                }
            }
        }
        if let Some(row) = self.rows.get(i) {
            row.data_type.input.update(cx, |input, cx| {
                input.set_value(data_type, w, cx);
            });
        }
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn toggle_primary(
        &mut self,
        i: usize,
        on: bool,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(model) = &mut self.model else {
            return;
        };
        match model {
            Model::Alter(d) => {
                if !d.original.can_primary {
                    return;
                }
                if let Some(c) = d.columns.get_mut(i) {
                    c.primary = on;
                }
            }
            Model::New(d) => {
                if let Some(c) = d.columns.get_mut(i) {
                    c.not_null = c.not_null || on;
                }
                if let Some(slot) = self.primary.get_mut(i) {
                    *slot = on;
                }
            }
        }
        self.sync_new_keys();
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn toggle_not_null(
        &mut self,
        i: usize,
        on: bool,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        if !self.column_can_not_null(i) {
            return;
        }
        if let Some(model) = &mut self.model {
            match model {
                Model::Alter(d) => {
                    if let Some(c) = d.columns.get_mut(i) {
                        c.not_null = on;
                    }
                }
                Model::New(d) => {
                    if let Some(c) = d.columns.get_mut(i) {
                        c.not_null = on;
                    }
                }
            }
        }
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn toggle_identity(
        &mut self,
        i: usize,
        on: bool,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(Model::New(d)) = &mut self.model else {
            return;
        };
        let identity = match d.dialect {
            Dialect::Pg => "BY DEFAULT",
            Dialect::Mysql | Dialect::Maria => "AUTO_INCREMENT",
            Dialect::Sqlite => "AUTOINCREMENT",
            Dialect::Ms => "IDENTITY",
            _ => return,
        };
        for (n, c) in d.columns.iter_mut().enumerate() {
            if n == i {
                c.identity = if on {
                    identity.to_owned()
                } else {
                    String::new()
                };
            } else if on && c.identity == identity {
                c.identity.clear();
            }
        }
        self.error = None;
        self.update_preview(w, cx);
    }

    fn free_name(&self, base: &str) -> String {
        let exists = |name: &str| match &self.model {
            Some(Model::Alter(d)) => d.columns.iter().any(|c| c.name == name),
            Some(Model::New(d)) => d.columns.iter().any(|c| c.name == name),
            None => false,
        };
        if !exists(base) {
            return base.to_owned();
        }
        (2..)
            .map(|n| format!("{base}{n}"))
            .find(|name| !exists(name))
            .unwrap()
    }

    pub(crate) fn add_column(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        if !self.can_alter() {
            return;
        }
        let doc_id = self.doc_id;
        let data_type = self
            .types()
            .first()
            .cloned()
            .unwrap_or_else(|| "text".to_owned());
        let row = {
            let Some(model) = &mut self.model else {
                return;
            };
            match model {
                Model::Alter(d) => {
                    d.columns.push(alter::Column {
                        data_type,
                        ..Default::default()
                    });
                }
                Model::New(d) => {
                    d.columns.push(create::Column {
                        data_type,
                        ..Default::default()
                    });
                    self.primary.push(false);
                }
            }
            let i = match model {
                Model::Alter(d) => d.columns.len() - 1,
                Model::New(d) => d.columns.len() - 1,
            };
            self.make_column_row(i, doc_id, w, cx)
        };
        w.focus(&row.name.input.focus_handle(cx));
        self.rows.push(row);
        self.row_scroll.scroll_to_bottom();
        self.column_scroll.set_offset(point(px(0.), px(0.)));
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn add_id(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        if !self.can_alter() {
            return;
        }
        let doc_id = self.doc_id;
        let name = self.free_name("id");
        let Some(model) = &mut self.model else {
            return;
        };
        let (data_type, identity, primary, not_null) = match model {
            Model::Alter(d) => {
                let ty = match d.original.dialect {
                    Dialect::Pg => "integer",
                    Dialect::Sqlite => "INTEGER",
                    Dialect::Mysql | Dialect::Maria | Dialect::Ms => "INT",
                    _ => "integer",
                };
                let has_primary = d.columns.iter().any(|c| c.primary);
                let primary = d.original.can_primary && !has_primary;
                (ty, String::new(), primary, primary)
            }
            Model::New(d) => {
                let (ty, identity) = match d.dialect {
                    Dialect::Pg => ("integer", "BY DEFAULT"),
                    Dialect::Sqlite => ("INTEGER", "AUTOINCREMENT"),
                    Dialect::Mysql | Dialect::Maria => ("INT", "AUTO_INCREMENT"),
                    Dialect::Ms => ("int", "IDENTITY"),
                    _ => ("integer", ""),
                };
                (ty, identity.to_owned(), true, true)
            }
        };
        let row = match model {
            Model::Alter(d) => {
                d.columns.push(alter::Column {
                    name,
                    data_type: data_type.to_owned(),
                    not_null,
                    primary,
                    ..Default::default()
                });
                let i = d.columns.len() - 1;
                self.make_column_row(i, doc_id, w, cx)
            }
            Model::New(d) => {
                d.columns.push(create::Column {
                    name,
                    data_type: data_type.to_owned(),
                    not_null,
                    identity,
                    ..Default::default()
                });
                self.primary.push(primary);
                let i = d.columns.len() - 1;
                self.make_column_row(i, doc_id, w, cx)
            }
        };
        self.rows.push(row);
        self.row_scroll.scroll_to_bottom();
        self.sync_new_keys();
        self.error = None;
        self.update_preview(w, cx);
    }

    fn make_column_row(
        &mut self,
        i: usize,
        doc_id: usize,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> ColumnRow {
        let (name, data_type, default, comment) = match &self.model {
            Some(Model::Alter(d)) => {
                let c = &d.columns[i];
                (c.name.clone(), c.data_type.clone(), c.default.clone(), None)
            }
            Some(Model::New(d)) => {
                let c = &d.columns[i];
                (
                    c.name.clone(),
                    c.data_type.clone(),
                    c.default.clone(),
                    Some(c.comment.clone()),
                )
            }
            None => (String::new(), String::new(), String::new(), None),
        };
        let id = self.row_id();
        ColumnRow {
            id,
            name: bind_text(
                Cell::ColumnName(i),
                doc_id,
                tr::designer_name(),
                &name,
                w,
                cx,
            ),
            data_type: bind_text(
                Cell::ColumnType(i),
                doc_id,
                tr::designer_type(),
                &data_type,
                w,
                cx,
            ),
            default: bind_text(
                Cell::ColumnDefault(i),
                doc_id,
                tr::designer_default(),
                &default,
                w,
                cx,
            ),
            comment: comment.map(|comment| {
                bind_text(
                    Cell::ColumnComment(i),
                    doc_id,
                    tr::designer_comment(),
                    &comment,
                    w,
                    cx,
                )
            }),
        }
    }

    pub(crate) fn remove_column(&mut self, i: usize, w: &mut Window, cx: &mut Context<Workspace>) {
        if !self.column_can_drop(i) {
            return;
        }
        if self.index_fields.iter().any(|cols| cols.contains(&i)) {
            self.error = Some(tr::designer_column_used().to_owned());
            cx.notify();
            return;
        }
        let Some(model) = &mut self.model else {
            return;
        };
        match model {
            Model::Alter(d) => {
                if i < d.columns.len() {
                    d.columns.remove(i);
                }
            }
            Model::New(d) => {
                if i < d.columns.len() {
                    d.columns.remove(i);
                }
                if i < self.primary.len() {
                    self.primary.remove(i);
                }
            }
        }
        for n in self.index_fields.iter_mut().flatten() {
            if *n > i {
                *n -= 1;
            }
        }
        if i < self.rows.len() {
            // Inputs capture their model position. Rebind the shifted rows so
            // edits after a deletion still reach the column shown in the grid.
            let remaining = self.rows.len() - 1;
            self.rows.truncate(i);
            for position in i..remaining {
                let row = self.make_column_row(position, self.doc_id, w, cx);
                self.rows.push(row);
            }
        }
        self.sync_indexes();
        self.sync_new_keys();
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn add_index(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        if !self.can_index() {
            return;
        }
        let doc_id = self.doc_id;
        let row = {
            let Some(model) = &mut self.model else {
                return;
            };
            match model {
                Model::Alter(d) => {
                    d.indexes.push(alter::Index::default());
                }
                Model::New(d) => {
                    d.indexes.push(create::Index::default());
                }
            }
            let i = match model {
                Model::Alter(d) => d.indexes.len() - 1,
                Model::New(d) => d.indexes.len() - 1,
            };
            self.index_fields.push(Vec::new());
            let id = self.row_id();
            IndexRow {
                id,
                name: bind_text(Cell::IndexName(i), doc_id, tr::designer_name(), "", w, cx),
            }
        };
        w.focus(&row.name.input.focus_handle(cx));
        self.index_rows.push(row);
        self.index_scroll.scroll_to_bottom();
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn remove_index(&mut self, i: usize, w: &mut Window, cx: &mut Context<Workspace>) {
        if !self.index_can_drop(i) {
            return;
        }
        if let Some(model) = &mut self.model {
            match model {
                Model::Alter(d) => {
                    if i < d.indexes.len() {
                        d.indexes.remove(i);
                    }
                }
                Model::New(d) => {
                    if i < d.indexes.len() {
                        d.indexes.remove(i);
                    }
                }
            }
        }
        if i < self.index_rows.len() {
            self.index_rows.remove(i);
        }
        if i < self.index_fields.len() {
            self.index_fields.remove(i);
        }
        // The cell inputs are bound to index positions; rebuild them so the
        // remaining rows edit the right indexes.
        self.rebuild_rows(w, cx);
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn add_index_column(
        &mut self,
        i: usize,
        column: usize,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        if !self.index_editable(i) || i >= self.index_fields.len() {
            return;
        }
        if self.index_fields[i].contains(&column) {
            return;
        }
        self.index_fields[i].push(column);
        self.sync_indexes();
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn remove_index_column(
        &mut self,
        i: usize,
        position: usize,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        if !self.index_editable(i) || i >= self.index_fields.len() {
            return;
        }
        if position < self.index_fields[i].len() {
            self.index_fields[i].remove(position);
            self.sync_indexes();
            self.error = None;
            self.update_preview(w, cx);
        }
    }

    pub(crate) fn toggle_index_unique(
        &mut self,
        i: usize,
        on: bool,
        w: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        if !self.index_editable(i) {
            return;
        }
        if let Some(model) = &mut self.model {
            match model {
                Model::Alter(d) => {
                    if let Some(idx) = d.indexes.get_mut(i) {
                        idx.unique = on;
                    }
                }
                Model::New(d) => {
                    if let Some(idx) = d.indexes.get_mut(i) {
                        idx.unique = on;
                    }
                }
            }
        }
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn revert(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        if self.applying {
            return;
        }
        self.model = self.initial.clone();
        self.rebuild_rows(w, cx);
        self.error = None;
        self.update_preview(w, cx);
    }

    pub(crate) fn update_preview(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        let doc_id = self.doc_id;
        let mut sql = String::new();
        let mut error = None;
        let mut warnings = Vec::new();
        let mut destructive = false;
        let mut changes = 0;
        match &self.model {
            Some(Model::Alter(d)) => {
                if d.changed() {
                    match d.preview() {
                        Ok(p) => {
                            sql = p.sql;
                            warnings = p.warnings;
                            destructive = p.destructive;
                            changes = p.changes;
                        }
                        Err(e) => error = Some(format!("{e:#}")),
                    }
                }
            }
            Some(Model::New(d)) => match d.sql() {
                Ok(text) => sql = text,
                Err(e) => error = Some(format!("{e:#}")),
            },
            None => {}
        }
        self.preview_error = error;
        self.warnings = warnings;
        self.destructive = destructive;
        self.changes = changes;
        if self.preview_sql != sql {
            self.preview_sql = sql;
            self.copied = false;
            self.pending_highlight = Some(cx.spawn_in(w, async move |this, cx| {
                Timer::after(std::time::Duration::from_millis(70)).await;
                let _ = cx.update(|w, cx| {
                    this.update(cx, |workspace, cx| {
                        workspace.designer_highlight(doc_id, w, cx)
                    })
                });
            }));
        }
        cx.notify();
    }

    pub(crate) fn highlight(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        self.pending_highlight = None;
        let sql = self.preview_sql.clone();
        self.preview
            .update(cx, |input, cx| input.set_value(sql, w, cx));
    }

    pub(crate) fn dirty(&self) -> bool {
        if self.applying {
            return true;
        }
        match &self.model {
            Some(Model::Alter(d)) => d.changed(),
            Some(model) => self
                .initial
                .as_ref()
                .is_some_and(|initial| model != initial),
            None => false,
        }
    }

    pub(crate) fn display_name(&self) -> String {
        let name = match &self.model {
            Some(Model::Alter(d)) => d.name.trim().to_owned(),
            Some(Model::New(d)) => d.name.trim().to_owned(),
            None => String::new(),
        };
        if !name.is_empty() {
            return format!("{}.{}", self.schema, name);
        }
        match &self.original {
            Some(id) => format!("{}.{}", id.schema, id.name),
            None => tr::designer_new_table().to_owned(),
        }
    }

    pub(crate) fn can_apply(&self) -> bool {
        if self.applying || self.model.is_none() {
            return false;
        }
        if self.preview_error.is_some() || self.preview_sql.trim().is_empty() {
            return false;
        }
        match &self.model {
            Some(Model::Alter(d)) => d.changed() && d.original.can_alter,
            Some(Model::New(d)) => {
                self.can_create()
                    && !d.name.trim().is_empty()
                    && !d.columns.is_empty()
                    && d.columns
                        .iter()
                        .all(|c| !c.name.trim().is_empty() && !c.data_type.trim().is_empty())
            }
            None => false,
        }
    }

    pub(crate) fn apply(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        if !self.can_apply() {
            return;
        }
        let Some(model) = self.model.clone() else {
            return;
        };
        let source = self.source.clone();
        let doc_id = self.doc_id;
        self.applying = true;
        self.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            match model {
                Model::Alter(draft) => {
                    draft.preflight(&source).map_err(|e| format!("{e:#}"))?;
                    draft.apply(&source).map_err(|e| format!("{e:#}"))?;
                    let before = draft.original.id.clone();
                    let after = TableId::new(&before.schema, &draft.name);
                    Ok(Applied::Alter { before, after })
                }
                Model::New(design) => {
                    design.apply(&source).map_err(|e| format!("{e:#}"))?;
                    Ok(Applied::New(TableId::new(&design.schema, &design.name)))
                }
            }
        });
        cx.spawn_in(w, async move |this, cx| {
            let result: Result<Applied, String> = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |workspace, cx| {
                    workspace.designer_applied(doc_id, result, w, cx)
                })
            });
        })
        .detach();
    }
}

fn bind_text(
    cell: Cell,
    doc_id: usize,
    placeholder: &str,
    value: &str,
    w: &mut Window,
    cx: &mut Context<Workspace>,
) -> Bound {
    let input = cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder(match cell {
                Cell::ColumnDefault(_) | Cell::ColumnComment(_) => String::new(),
                _ => placeholder.to_owned(),
            })
            .default_value(value.to_owned())
    });
    let sub = cx.subscribe_in(
        &input,
        w,
        move |workspace: &mut Workspace, input, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                workspace.designer_text(doc_id, cell, value, w, cx);
            }
        },
    );
    Bound { input, _sub: sub }
}

impl Workspace {
    pub(crate) fn designer_loaded(
        &mut self,
        doc_id: usize,
        result: Result<Loaded, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.docs.iter().position(|d| d.id == doc_id) else {
            return;
        };
        let Content::Designer(d) = &mut self.docs[i].content else {
            return;
        };
        d.loading = None;
        match result {
            Ok(loaded) => d.install(loaded, w, cx),
            Err(error) => d.loading_error = Some(error),
        }
        cx.notify();
    }

    pub(crate) fn designer_highlight(
        &mut self,
        doc_id: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.docs.iter().position(|d| d.id == doc_id) else {
            return;
        };
        let Content::Designer(d) = &mut self.docs[i].content else {
            return;
        };
        d.highlight(w, cx);
    }

    pub(crate) fn designer_text(
        &mut self,
        doc_id: usize,
        cell: Cell,
        value: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.docs.iter().position(|d| d.id == doc_id) else {
            return;
        };
        let name = {
            let Content::Designer(d) = &mut self.docs[i].content else {
                return;
            };
            d.set_text(cell, value, w, cx);
            d.display_name()
        };
        self.docs[i].name = name;
        self.save_tabs_later(cx);
        cx.notify();
    }

    pub(crate) fn designer_set_type(
        &mut self,
        doc_id: usize,
        i: usize,
        data_type: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.docs.iter().position(|d| d.id == doc_id) else {
            return;
        };
        let Content::Designer(d) = &mut self.docs[doc].content else {
            return;
        };
        d.set_type(i, data_type, w, cx);
    }

    pub(crate) fn designer_toggle(
        &mut self,
        doc_id: usize,
        action: DesignerToggle,
        on: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.docs.iter().position(|d| d.id == doc_id) else {
            return;
        };
        let Content::Designer(d) = &mut self.docs[doc].content else {
            return;
        };
        match action {
            DesignerToggle::Primary(i) => d.toggle_primary(i, on, w, cx),
            DesignerToggle::NotNull(i) => d.toggle_not_null(i, on, w, cx),
            DesignerToggle::Identity(i) => d.toggle_identity(i, on, w, cx),
            DesignerToggle::IndexUnique(i) => d.toggle_index_unique(i, on, w, cx),
        }
    }

    pub(crate) fn designer_action(
        &mut self,
        doc_id: usize,
        action: DesignerAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.docs.iter().position(|d| d.id == doc_id) else {
            return;
        };
        let Content::Designer(d) = &mut self.docs[doc].content else {
            return;
        };
        match action {
            DesignerAction::AddColumn => d.add_column(w, cx),
            DesignerAction::AddId => d.add_id(w, cx),
            DesignerAction::AddIndex => d.add_index(w, cx),
            DesignerAction::Revert => d.revert(w, cx),
            DesignerAction::Apply => d.apply(w, cx),
            DesignerAction::Retry => d.retry(w, cx),
            DesignerAction::TogglePreview => {
                d.preview_collapsed = !d.preview_collapsed;
                cx.notify();
            }
            DesignerAction::ToggleWarnings => {
                d.warnings_expanded = !d.warnings_expanded;
                cx.notify();
            }
            DesignerAction::Copy => {
                let sql = d.preview_sql.clone();
                if !sql.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(sql));
                    d.copied = true;
                    cx.notify();
                }
            }
            DesignerAction::Section(section) => {
                d.section = section;
                cx.notify();
            }
            DesignerAction::RemoveColumn(i) => d.remove_column(i, w, cx),
            DesignerAction::RemoveIndex(i) => d.remove_index(i, w, cx),
            DesignerAction::AddIndexColumn(i, column) => d.add_index_column(i, column, w, cx),
            DesignerAction::RemoveIndexColumn(i, position) => {
                d.remove_index_column(i, position, w, cx)
            }
        }
    }

    pub(crate) fn designer_applied(
        &mut self,
        doc_id: usize,
        result: Result<Applied, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.docs.iter().position(|d| d.id == doc_id) else {
            return;
        };
        let applied = match result {
            Ok(applied) => {
                if let Content::Designer(d) = &mut self.docs[i].content {
                    d.applying = false;
                    d.error = None;
                }
                applied
            }
            Err(error) => {
                if let Content::Designer(d) = &mut self.docs[i].content {
                    d.applying = false;
                    d.error = Some(error);
                }
                cx.notify();
                return;
            }
        };
        match &applied {
            Applied::Alter { before, after } => {
                let (before, after) = (before.clone(), after.clone());
                self.table_modified(&before, &after, w, cx);
                // `table_modified` reloads matching designer tabs; make sure
                // this one points at the renamed table even if the catalog
                // entry was already gone.
                let title = format!("{}.{}", after.schema, after.name);
                self.docs[i].name = title.clone();
                if let Content::Designer(d) = &mut self.docs[i].content
                    && d.original.as_ref() != Some(&after)
                {
                    d.schema.clone_from(&after.schema);
                    d.original = Some(after.clone());
                    d.reset(w, cx);
                }
            }
            Applied::New(id) => {
                let id = id.clone();
                let title = format!("{}.{}", id.schema, id.name);
                self.docs[i].name = title.clone();
                if let Content::Designer(d) = &mut self.docs[i].content {
                    d.schema.clone_from(&id.schema);
                    d.original = Some(id.clone());
                    d.reset(w, cx);
                }
                self.refresh_catalog(cx);
            }
        }
        self.save_tabs_later(cx);
        let message = match applied {
            Applied::Alter { after, .. } => {
                tr::designer_applied(format!("{}.{}", after.schema, after.name))
            }
            Applied::New(id) => tr::designer_created(format!("{}.{}", id.schema, id.name)),
        };
        w.push_notification(Notification::success(message), cx);
        cx.notify();
    }
}

#[derive(Clone, Copy)]
pub(crate) enum DesignerToggle {
    Primary(usize),
    NotNull(usize),
    Identity(usize),
    IndexUnique(usize),
}

#[derive(Clone, Copy)]
pub(crate) enum DesignerAction {
    AddColumn,
    AddId,
    AddIndex,
    Revert,
    Apply,
    Retry,
    Copy,
    TogglePreview,
    ToggleWarnings,
    Section(Section),
    RemoveColumn(usize),
    RemoveIndex(usize),
    AddIndexColumn(usize, usize),
    RemoveIndexColumn(usize, usize),
}
