//! Glue between the grid crate and the workspace: the workspace and its tabs
//! implement the host traits defined in `dbhero-grid`.
use super::*;
use dbhero_editor::Statement;
use dbhero_grid::{GridDoc, GridHost, GridPrefs};

impl GridDoc for Document {
    fn output(&self) -> &dbhero_grid::Output {
        &self.output
    }
    fn output_mut(&mut self) -> &mut dbhero_grid::Output {
        &mut self.output
    }
    fn table_index(&self) -> Option<usize> {
        Document::table_index(self)
    }
    fn data_table(&self) -> Option<usize> {
        match self.content {
            Content::Table {
                index,
                page: Page::Data,
            } => Some(index),
            _ => None,
        }
    }
    fn is_sql(&self) -> bool {
        Document::is_sql(self)
    }
    fn jump_error(&self, w: &mut Window, cx: &mut App) {
        if let Content::Sql(c) = &self.content
            && let Some(e) = &self.output.error
        {
            e.jump(&c.editor, w, cx);
        }
    }
}

impl GridHost for Workspace {
    fn active(&self) -> usize {
        self.active
    }
    fn compact(&self) -> bool {
        self.compact
    }
    fn export(&self) -> &dbhero_grid::ExportStatus {
        &self.export
    }
    fn export_mut(&mut self) -> &mut dbhero_grid::ExportStatus {
        &mut self.export
    }
    fn prefs(cx: &App) -> GridPrefs {
        let prefs = Preferences::current(cx);
        GridPrefs {
            grid: prefs.grid,
            page_size: prefs.page_size,
        }
    }
    fn catalog_refreshing(&self) -> bool {
        self.catalog.refreshing()
    }
    fn catalog_failed(&self, index: usize) -> bool {
        self.catalog.errors.contains_key(&index)
    }
    fn load_table(&mut self, index: usize, cx: &mut Context<Self>) {
        Workspace::load_table(self, index, cx);
    }
    fn execute(
        &mut self,
        tab: usize,
        statements: Vec<Statement>,
        paging: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Workspace::execute(self, tab, statements, paging, w, cx);
    }
    fn page_to(&mut self, offset: usize, limit: usize, w: &mut Window, cx: &mut Context<Self>) {
        Workspace::page_to(self, offset, limit, w, cx);
    }
    fn add_console(
        &mut self,
        sql: String,
        name: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Workspace::add_console(self, sql, name, w, cx);
    }
    fn open_table_data(
        &mut self,
        index: usize,
        browse: Option<dbhero_engine::browse::Browse>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_table_with(index, Some(Page::Data), browse, w, cx);
    }
    fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        Workspace::run(self, w, cx);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tabs_ui_tests;
#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
