use gpui::{App, KeyBinding};
use gpui_component::input;

// GPUI on Windows passes the character from MapVirtualKeyW, including
// uppercase Cyrillic. KeyBinding::new only matches the exact key string.
// Keep these scoped to Input, so the grid continues to copy its own cells.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys(bindings());
}

fn bindings() -> Vec<KeyBinding> {
    let scope = Some("Input");
    let mut keys = Vec::new();
    if !cfg!(target_os = "macos") {
        keys.extend([
            KeyBinding::new("ctrl-insert", input::Copy, scope),
            KeyBinding::new("shift-insert", input::Paste, scope),
            KeyBinding::new("shift-delete", input::Cut, scope),
        ]);
    }
    fn aliases<T: gpui::Action + Clone>(keys: &mut Vec<KeyBinding>, letter: char, action: T) {
        for key in [letter, letter.to_uppercase().next().unwrap()] {
            keys.push(KeyBinding::new(
                &format!("secondary-{key}"),
                action.clone(),
                Some("Input"),
            ));
        }
    }
    aliases(&mut keys, 'с', input::Copy);
    aliases(&mut keys, 'м', input::Paste);
    aliases(&mut keys, 'ч', input::Cut);
    aliases(&mut keys, 'ф', input::SelectAll);
    aliases(&mut keys, 'я', input::Undo);
    aliases(&mut keys, 'н', input::Redo);
    keys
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
