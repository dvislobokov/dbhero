//! Application state the editor works against.
//!
//! The application implements [`EditorHost`] for its workspace and the two
//! document traits for its tab types; everything else lives in this crate.
use super::{Completion, Definition, Index, Problem};
use dbhero_engine as db;
use dbhero_engine::{Source, Table};
use dbhero_ui::{Palette, motion};
use gpui::{App, Context, Entity, FocusHandle, Task, Window};
use gpui_component::input::InputState;
use std::sync::Arc;

/// Editor-related preferences read from the application settings.
#[derive(Clone, Copy)]
pub struct EditorOptions {
    pub auto_suggest: bool,
    pub syntax_check: bool,
    pub indent: u8,
    pub uppercase: bool,
}

pub trait EditorConsole {
    fn editor(&self) -> &Entity<InputState>;
    fn show_history(&self) -> bool;
    fn schema(&self) -> Option<&str>;
    fn completion_schema(&self, namespace: &db::Namespace) -> Option<String>;
    fn set_validation(&mut self, task: Option<Task<()>>);
}

pub trait EditorDoc: 'static {
    type Console: EditorConsole;
    fn id(&self) -> usize;
    fn sql_console(&self) -> Option<&Self::Console>;
    fn sql_console_mut(&mut self) -> Option<&mut Self::Console>;
    fn busy(&self) -> bool;
    fn set_error(&mut self, problem: Problem);
    fn focus_member(&mut self, member: Option<(&'static str, String)>);
    fn set_name(&mut self, name: String);
}

pub trait EditorHost: Sized + 'static {
    type Doc: EditorDoc;

    fn docs(&self) -> &[Self::Doc];
    fn docs_mut(&mut self) -> &mut [Self::Doc];
    fn doc(&self) -> &Self::Doc;
    fn doc_mut(&mut self) -> &mut Self::Doc;
    fn language(&self) -> &Arc<Index>;
    fn tables(&self) -> &[Table];
    fn source(&self) -> &Source;
    fn namespace(&self) -> &db::Namespace;
    fn definition(&self) -> Option<&Definition>;
    fn set_definition(&mut self, definition: Option<Definition>);
    fn take_definition(&mut self) -> Option<Definition>;
    fn completion(&self) -> &Completion;
    fn completion_mut(&mut self) -> &mut Completion;
    fn palette(&self) -> Palette;
    fn light(&self) -> bool;
    fn tree_focus(&self) -> &FocusHandle;
    fn dialogs(&mut self) -> &mut motion::Layer<Self>;
    fn options(&self, cx: &App) -> EditorOptions;
    fn allocate_id(&mut self) -> usize;

    /// Open a new SQL console with the given title and text.
    fn open_sql(&mut self, title: String, sql: String, w: &mut Window, cx: &mut Context<Self>);
    /// Show the structure page of a table.
    fn open_structure(&mut self, table_index: usize, w: &mut Window, cx: &mut Context<Self>);
    /// Open a console, name it after the object and run it immediately.
    fn open_and_run(&mut self, sql: String, name: String, w: &mut Window, cx: &mut Context<Self>);
    fn run_current(&mut self, w: &mut Window, cx: &mut Context<Self>);
    fn run_script(&mut self, w: &mut Window, cx: &mut Context<Self>);
    fn stop_current(&mut self, cx: &mut Context<Self>);
}
