use gpui::{App, KeyBinding};
use gpui_component::input;

// GPUI on Windows passes the character from MapVirtualKeyW, including
// uppercase Cyrillic. KeyBinding::new only matches the exact key string.
// Keep these scoped to Input, so the grid continues to copy its own cells.
pub fn init(cx: &mut App) {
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
