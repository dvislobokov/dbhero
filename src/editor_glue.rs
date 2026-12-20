//! Glue between the editor crate and the workspace: the workspace and its SQL
//! tabs implement the host traits defined in `dbhero-editor`.
use super::*;
use dbhero_editor::{
    Completion, Definition, EditorConsole, EditorDoc, EditorHost, EditorOptions, Problem,
};

impl EditorConsole for documents::Console {
    fn editor(&self) -> &Entity<InputState> {
        &self.editor
    }
    fn show_history(&self) -> bool {
        self.show_history
    }
    fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }
    fn completion_schema(&self, namespace: &dbhero_engine::Namespace) -> Option<String> {
        documents::Console::completion_schema(self, namespace)
    }
    fn set_validation(&mut self, task: Option<Task<()>>) {
        self.validation = task;
    }
}

impl EditorDoc for Document {
    type Console = documents::Console;
    fn id(&self) -> usize {
        self.id
    }
    fn sql_console(&self) -> Option<&Self::Console> {
        match &self.content {
            Content::Sql(c) => Some(c),
            _ => None,
        }
    }
    fn sql_console_mut(&mut self) -> Option<&mut Self::Console> {
        self.sql_mut()
    }
    fn busy(&self) -> bool {
        Document::busy(self)
    }
    fn set_error(&mut self, problem: Problem) {
        self.output.error = Some(problem);
    }
    fn focus_member(&mut self, member: Option<(&'static str, String)>) {
        Document::focus_member(self, member);
    }
    fn set_name(&mut self, name: String) {
        self.name = name;
    }
}

impl EditorHost for Workspace {
    type Doc = Document;
    fn docs(&self) -> &[Self::Doc] {
        &self.docs
    }
    fn docs_mut(&mut self) -> &mut [Self::Doc] {
        &mut self.docs
    }
    fn doc(&self) -> &Self::Doc {
        Workspace::doc(self)
    }
    fn doc_mut(&mut self) -> &mut Self::Doc {
        Workspace::doc_mut(self)
    }
    fn language(&self) -> &std::sync::Arc<dbhero_editor::Index> {
        &self.language
    }
    fn tables(&self) -> &[Table] {
        &self.tables
    }
    fn source(&self) -> &Source {
        &self.source
    }
    fn namespace(&self) -> &dbhero_engine::Namespace {
        &self.catalog.namespace
    }
    fn definition(&self) -> Option<&Definition> {
        self.definition.as_ref()
    }
    fn set_definition(&mut self, definition: Option<Definition>) {
        self.definition = definition;
    }
    fn take_definition(&mut self) -> Option<Definition> {
        self.definition.take()
    }
    fn completion(&self) -> &Completion {
        &self.completion
    }
    fn completion_mut(&mut self) -> &mut Completion {
        &mut self.completion
    }
    fn palette(&self) -> Palette {
        Workspace::palette(self)
    }
    fn light(&self) -> bool {
        self.light
    }
    fn tree_focus(&self) -> &FocusHandle {
        &self.tree_focus
    }
    fn dialogs(&mut self) -> &mut motion::Layer<Self> {
        &mut self.dialogs
    }
    fn options(&self, cx: &App) -> EditorOptions {
        let prefs = Preferences::current(cx);
        EditorOptions {
            auto_suggest: prefs.auto_suggest,
            syntax_check: prefs.syntax_check,
            indent: prefs.indent,
            uppercase: prefs.uppercase,
        }
    }
    fn allocate_id(&mut self) -> usize {
        Workspace::allocate_id(self)
    }
    fn open_sql(&mut self, title: String, sql: String, w: &mut Window, cx: &mut Context<Self>) {
        let doc = Document::console(self.allocate_id(), title, sql, self.source.dialect(), w, cx);
        self.add_doc(doc, w, cx);
    }
    fn open_structure(&mut self, table_index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.open_table(table_index, Some(Page::Structure), w, cx);
    }
    fn open_and_run(&mut self, sql: String, name: String, w: &mut Window, cx: &mut Context<Self>) {
        self.add_console(sql, None, w, cx);
        self.doc_mut().name = name;
        self.run(w, cx);
    }
    fn run_current(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.run(w, cx);
    }
    fn run_script(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.request_batch(run::Mode::Script, w, cx);
    }
    fn stop_current(&mut self, cx: &mut Context<Self>) {
        self.stop_job(cx);
    }
}

impl Workspace {
    pub fn show_catalog_entry(
        &mut self,
        key: catalog::Branch,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let schema = key.0.name(&self.catalog).unwrap_or_default();
        let Some(object) = self
            .catalog
            .groups
            .get(&key)
            .and_then(|r| r.as_ref().ok())
            .and_then(|entries| entries.object(index, schema, key.1))
        else {
            return;
        };
        if object.kind == dbhero_engine::catalog::Category::RedisKeys {
            self.open_redis_key(&object.name, &object.detail, w, cx);
            return;
        }
        let parent = match key.0 {
            catalog::Scope::Schema(_) => object.schema.clone(),
            catalog::Scope::Database => self.source.label(),
            catalog::Scope::Server => self.source.endpoint(),
        };
        self.show_object_definition(object, parent, w, cx);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use crate::{Content, Root, Source, Workspace, run::wait_for_console};
    use gpui::{AppContext, ClipboardItem, Entity, TestAppContext, VisualTestContext};
    use gpui_component::input::InputState;

    fn console(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Workspace>,
        Entity<InputState>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::init_components);
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let source = Source::demo();
            let catalog = crate::catalog::Prepared::new(&source, source.catalog().unwrap());
            let view =
                cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
            workspace = Some(view.clone());
            Root::new(view, w, cx)
        });
        let view = workspace.unwrap();
        let editor = cx.update(|w, cx| {
            let Content::Sql(console) = &view.read(cx).doc().content else {
                unreachable!()
            };
            let editor = console.editor.clone();
            editor.update(cx, |input, cx| input.focus(w, cx));
            editor
        });
        (view, editor, cx)
    }

    #[gpui::test]
    fn sql_editor_clipboard(cx: &mut TestAppContext) {
        let (_view, editor, cx) = console(cx);
        let mut shortcuts = vec![
            ("secondary-a", "secondary-c", "secondary-x", "secondary-v"),
            ("secondary-Ф", "secondary-С", "secondary-Ч", "secondary-М"),
            ("secondary-ф", "secondary-с", "secondary-ч", "secondary-м"),
        ];
        if !cfg!(target_os = "macos") {
            shortcuts.push(("ctrl-a", "ctrl-insert", "shift-delete", "shift-insert"));
        }
        let sql = "select 'Привет';\nselect '世界';";
        for (select, copy, cut, paste) in shortcuts {
            cx.write_to_clipboard(ClipboardItem::new_string(sql.into()));
            cx.simulate_keystrokes(select);
            cx.simulate_keystrokes(paste);
            assert_eq!(
                editor.read_with(cx, |input, _| input.value()),
                sql,
                "{paste}"
            );
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            cx.simulate_keystrokes(select);
            cx.simulate_keystrokes(copy);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                sql,
                "{copy}"
            );
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            cx.simulate_keystrokes(cut);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                sql,
                "{cut}"
            );
            assert!(editor.read_with(cx, |input, _| input.value().is_empty()));
            cx.simulate_keystrokes(paste);
            assert_eq!(
                editor.read_with(cx, |input, _| input.value()),
                sql,
                "{paste}"
            );
        }
        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![]);
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
        cx.simulate_keystrokes("secondary-a secondary-v");
        assert_eq!(editor.read_with(cx, |input, _| input.value()), sql);
    }

    #[gpui::test]
    fn run_as_written_skips_named_values_and_allows_the_next_command(cx: &mut TestAppContext) {
        let (view, editor, cx) = console(cx);
        let sql = "SELECT :server_value;";
        cx.write_to_clipboard(ClipboardItem::new_string(sql.into()));
        cx.simulate_keystrokes("secondary-a secondary-v secondary-enter");
        let action = cx.debug_bounds("run-without-substitution").unwrap();
        cx.simulate_click(action.center(), gpui::Modifiers::none());
        wait_for_console(&view, cx);
        view.read_with(cx, |v, _| {
            assert!(v.parameters.is_none());
            assert!(v.doc().session_status().is_some());
            // SQLite reports an unbound value instead of receiving ''.
            assert!(v.doc().output.error.is_some());
        });
        assert_eq!(editor.read_with(cx, |input, _| input.value()), sql);
        cx.write_to_clipboard(ClipboardItem::new_string("SELECT 17;".into()));
        cx.simulate_keystrokes("secondary-a secondary-v secondary-enter");
        wait_for_console(&view, cx);
        view.read_with(cx, |v, _| {
            assert!(v.doc().output.error.is_none());
            assert_eq!(v.doc().output.grid.rows[0][0], "17");
        });
    }

    #[gpui::test]
    fn run_script_executes_past_the_result_tab_limit(cx: &mut TestAppContext) {
        let (view, _, cx) = console(cx);
        let sql = format!(
            "CREATE TEMP TABLE n(i int); {} SELECT count(*) FROM n;",
            "INSERT INTO n VALUES(1);".repeat(75)
        );
        cx.write_to_clipboard(ClipboardItem::new_string(sql));
        cx.simulate_keystrokes("secondary-a secondary-v secondary-shift-enter");
        wait_for_console(&view, cx);
        view.read_with(cx, |v, _| {
            assert!(v.doc().output.error.is_none());
            assert_eq!(v.doc().output.grid.rows[0][0], "75");
            assert_eq!(v.doc().output.grid.result_index, 76);
        });
    }

    #[gpui::test]
    fn only_the_focused_editor_submits_sql(cx: &mut TestAppContext) {
        let (view, editor, cx) = console(cx);
        let sql = "SELECT 'тест';";
        cx.write_to_clipboard(ClipboardItem::new_string(sql.into()));
        cx.simulate_keystrokes("secondary-a secondary-v secondary-a");
        cx.update(|w, cx| {
            let filter = view.read(cx).doc().output.filter.clone();
            filter.update(cx, |input, cx| input.focus(w, cx));
        });
        cx.simulate_keystrokes("secondary-enter secondary-shift-enter");
        assert!(view.read_with(cx, |v, _| v.doc().session_status().is_none()));
        cx.update(|w, cx| editor.update(cx, |input, cx| input.focus(w, cx)));
        cx.simulate_keystrokes("secondary-a secondary-enter");
        wait_for_console(&view, cx);
        assert_eq!(editor.read_with(cx, |input, _| input.value()), sql);
        view.read_with(cx, |v, _| {
            assert!(v.doc().session_status().is_some());
            assert_eq!(v.doc().output.grid.rows[0][0], "тест");
        });
    }
}
