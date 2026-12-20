//! Host traits connecting the result grid to the workspace that owns it.
use super::*;
use dbhero_editor::EditorHost;

/// Visual preferences the grid reads from the application settings.
#[derive(Clone)]
pub struct GridPrefs {
    pub grid: presentation::GridOptions,
    pub page_size: usize,
}

/// The parts of a document the grid renders and edits.
pub trait GridDoc: 'static {
    fn output(&self) -> &Output;
    fn output_mut(&mut self) -> &mut Output;
    fn table_index(&self) -> Option<usize>;
    /// The table index only while the table tab shows its data page.
    fn data_table(&self) -> Option<usize>;
    fn is_sql(&self) -> bool;
    fn jump_error(&self, w: &mut Window, cx: &mut App);
}

/// Workspace operations the grid delegates to the application.
pub trait GridHost: EditorHost<Doc: GridDoc> {
    fn active(&self) -> usize;
    fn compact(&self) -> bool;
    fn export(&self) -> &ExportStatus;
    fn export_mut(&mut self) -> &mut ExportStatus;
    fn prefs(cx: &App) -> GridPrefs;
    fn catalog_refreshing(&self) -> bool;
    fn catalog_failed(&self, index: usize) -> bool;
    fn load_table(&mut self, index: usize, cx: &mut Context<Self>);
    fn execute(
        &mut self,
        tab: usize,
        statements: Vec<Statement>,
        paging: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    );
    fn page_to(&mut self, offset: usize, limit: usize, w: &mut Window, cx: &mut Context<Self>);
    fn add_console(
        &mut self,
        sql: String,
        name: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    );
    fn open_table_data(
        &mut self,
        index: usize,
        browse: Option<Browse>,
        w: &mut Window,
        cx: &mut Context<Self>,
    );
    fn run(&mut self, w: &mut Window, cx: &mut Context<Self>);
}
