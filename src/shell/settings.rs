use super::*;
use crate::i18n::Language;
use crate::results::presentation::GridOptions;
use anyhow::{Context as _, Result};
use gpui_component::input::InputEvent;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
mod controls;
mod sections;
mod view;
use sections::Tab;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    language: Language,
    pub show_saved_connections: bool,
    pub light: bool,
    pub motion: bool,
    pub translucent: bool,
    pub editor_translucent: bool,
    pub translucency: u8,
    pub blur: bool,
    font_size: u8,
    pub compact: bool,
    pub grid: GridOptions,
    pub page_size: usize,
    pub indent: u8,
    pub auto_suggest: bool,
    pub uppercase: bool,
    pub syntax_check: bool,
    pub history_size: usize,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Language::default(),
            show_saved_connections: false,
            light: false,
            motion: true,
            translucent: true,
            editor_translucent: true,
            translucency: 2,
            blur: true,
            font_size: 15,
            compact: false,
            grid: GridOptions::default(),
            page_size: db::LIMIT,
            indent: 2,
            auto_suggest: true,
            uppercase: true,
            syntax_check: true,
            history_size: 30,
        }
    }
}

impl Global for Preferences {}

impl Preferences {
    pub fn panel_alpha(self) -> f32 {
        if !self.translucent {
            return 1.;
        }
        // Light surfaces need a white base even over a completely black desktop.
        if self.light {
            return match self.translucency {
                1 => 0.97,
                3 => 0.87,
                _ => 0.93,
            };
        }
        match self.translucency {
            1 => 0.84,
            3 => 0.62,
            _ => 0.70,
        }
    }

    pub fn editor_alpha(self) -> f32 {
        if !self.editor_translucent {
            return 1.;
        }
        if self.light {
            return match self.translucency {
                1 => 0.985,
                3 => 0.925,
                _ => 0.965,
            };
        }
        match self.translucency {
            1 => 0.90,
            3 => 0.72,
            _ => 0.80,
        }
    }

    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
    pub(super) fn load() -> Result<Self> {
        Self::read(&profiles::path()?.with_file_name("settings.json"))
    }

    fn read(path: &Path) -> Result<Self> {
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let mut prefs: Self = serde_json::from_slice(&data)?;
        prefs.font_size = prefs.font_size.clamp(11, 28);
        prefs.grid = prefs.grid.normalized();
        if !(1..=3).contains(&prefs.translucency) {
            prefs.translucency = Self::default().translucency;
        }
        if !(1..=10_000).contains(&prefs.page_size) {
            prefs.page_size = db::LIMIT;
        }
        if ![2, 4].contains(&prefs.indent) {
            prefs.indent = 2;
        }
        if ![0, 10, 30, 100].contains(&prefs.history_size) {
            prefs.history_size = 30;
        }
        Ok(prefs)
    }

    fn write(self, path: &Path) -> Result<()> {
        let dir = path.parent().context(tr::config_path())?;
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(tmp.as_file_mut(), &self)?;
        tmp.as_file_mut().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }

    pub(super) fn apply(self, cx: &mut App) {
        cx.set_global(self);
        self.language.activate();
        set_theme(self.light, self.font_size, cx);
    }
}

pub(super) struct Dialog {
    draft: Preferences,
    tab: Tab,
    search: Entity<InputState>,
    page_size: Entity<InputState>,
    query: String,
    scroll: ScrollHandle,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    error: Option<String>,
}

impl Shell {
    pub(super) fn open_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.has_dialog() {
            return;
        }
        let previous = w.focused(cx);
        let focus = cx.focus_handle();
        self.sessions[self.active]
            .view
            .update(cx, |v, cx| v.dismiss_completion(cx));
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr::grid_search()));
        let page_size = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(self.preferences.page_size.to_string())
                .validate(|s, _| s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit()))
        });
        cx.subscribe(&search, |shell, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(dialog) = &mut shell.settings
                && dialog.search == field
            {
                dialog.query = field.read(cx).value().trim().to_lowercase();
                if !dialog.tab.matches(&dialog.query)
                    && let Some(tab) = Tab::ALL.into_iter().find(|t| t.matches(&dialog.query))
                {
                    dialog.tab = tab;
                }
                dialog.scroll = ScrollHandle::new();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&page_size, |shell, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(dialog) = &mut shell.settings
                && dialog.page_size == field
            {
                dialog.draft.page_size = field.read(cx).value().parse().unwrap_or_default();
                if dialog.error.as_deref() == Some(tr::grid_limit_error()) {
                    dialog.error = None;
                }
                cx.notify();
            }
        })
        .detach();
        search.update(cx, |field, cx| field.focus(w, cx));
        self.settings = Some(Dialog {
            search,
            page_size,
            query: String::new(),
            scroll: ScrollHandle::new(),
            draft: self.preferences,
            tab: Tab::General,
            focus,
            previous,
            error: self
                .settings_unreadable
                .then(|| tr::settings_read_error().to_owned()),
        });
        cx.notify();
    }

    fn dismiss_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.settings.take() {
            motion::set_enabled(self.preferences.motion, cx);
            if let Some(previous) = &dialog.previous {
                w.focus(previous);
            } else {
                w.blur();
            }
            let p = Palette::new(self.preferences.light);
            self.dialogs.close(cx, move |cx| dialog.render(p, cx));
            cx.notify();
        }
    }

    pub(super) fn settings_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &event.keystroke;
        if let Some(dialog) = &self.settings {
            let searching = dialog.search.read(cx).focus_handle(cx).is_focused(w);
            let sizing = dialog.page_size.read(cx).focus_handle(cx).is_focused(w);
            let editing = dialog.focus.is_focused(w) || searching || sizing;
            match k.key.as_str() {
                "f" if k.modifiers.secondary() => dialog.search.update(cx, |field, cx| {
                    field.focus(w, cx);
                    field.select_all_text(cx)
                }),
                "escape" if editing && !dialog.query.is_empty() => dialog
                    .search
                    .update(cx, |field, cx| field.set_value("", w, cx)),
                "escape" if editing => self.dismiss_settings(w, cx),
                "enter" if searching && !dialog.query.is_empty() && !k.modifiers.secondary() => {
                    dialog
                        .search
                        .update(cx, |field, cx| field.set_value("", w, cx));
                    w.focus(&dialog.focus);
                }
                "enter" if editing || k.modifiers.secondary() => {
                    self.save_settings(dialog.draft, w, cx)
                }
                _ => return false,
            }
            w.prevent_default();
            return true;
        }
        if k.key == "," && k.modifiers.secondary() && self.manager.is_none() {
            self.open_settings(w, cx);
            return true;
        }
        false
    }

    pub(super) fn toggle_theme(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let draft = Preferences {
            light: !self.preferences.light,
            ..self.preferences
        };
        if self.settings_unreadable {
            self.open_settings(w, cx);
            if let Some(dialog) = &mut self.settings {
                dialog.tab = Tab::Appearance;
                dialog.draft = draft;
            }
        } else {
            self.save_settings(draft, w, cx);
        }
    }

    fn save_settings(&mut self, draft: Preferences, w: &mut Window, cx: &mut Context<Self>) {
        if !(1..=10_000).contains(&draft.page_size) {
            if let Some(dialog) = &mut self.settings {
                dialog
                    .search
                    .update(cx, |field, cx| field.set_value("", w, cx));
                dialog.tab = Tab::Layout;
                dialog.scroll = ScrollHandle::new();
                dialog.error = Some(tr::grid_limit_error().to_owned());
                dialog.page_size.update(cx, |field, cx| field.focus(w, cx));
                cx.notify();
            }
            return;
        }
        if draft.grid.read_only
            && !self.preferences.grid.read_only
            && self.sessions.iter().any(|session| {
                session
                    .view
                    .read(cx)
                    .docs
                    .iter()
                    .any(|doc| doc.output.pending_edits() || doc.output.writing())
            })
        {
            if let Some(dialog) = &mut self.settings {
                dialog.error = Some(tr::grid_unsaved().to_owned());
            }
            cx.notify();
            return;
        }
        if let Err(e) =
            profiles::path().and_then(|path| draft.write(&path.with_file_name("settings.json")))
        {
            self.open_settings(w, cx);
            if let Some(dialog) = &mut self.settings {
                dialog.error = Some(format!("{} · {e}", tr::settings_error()));
                dialog.draft = draft;
            }
            cx.notify();
            return;
        }
        let old = self.preferences;
        let translate = draft.language != old.language;
        self.settings_unreadable = false;
        self.preferences = draft;
        draft.apply(cx);
        if draft.show_saved_connections != old.show_saved_connections {
            self.reload_saved(cx);
        }
        crate::ui::apply_backdrop(draft, w, cx);
        for session in &self.sessions {
            session.view.update(cx, |v, cx| {
                v.light = draft.light;
                if draft.compact != old.compact {
                    v.compact = draft.compact;
                }
                if !draft.auto_suggest {
                    v.dismiss_completion(cx);
                }
                for doc in &mut v.docs {
                    if draft.grid != old.grid {
                        doc.output.configure_grid(draft.grid);
                    }
                    if let Some(c) = doc.sql_mut() {
                        c.history.configure(draft.history_size, translate, w, cx);
                        if !draft.syntax_check && old.syntax_check {
                            c.validation = None;
                            c.editor.update(cx, |input, cx| {
                                if let Some(diagnostics) = input.diagnostics_mut() {
                                    diagnostics.clear();
                                    cx.notify();
                                }
                            });
                        }
                    }
                }
                if draft.syntax_check && !old.syntax_check {
                    v.validate_later(v.doc().id, cx);
                }
                if translate {
                    for doc in &mut v.docs {
                        if let Some(diagram) = doc.diagram() {
                            doc.name = diagram.localize(w, cx);
                        } else if doc.is_monitor() {
                            doc.name = tr::statistics().into();
                        }
                        doc.output.filter.update(cx, |field, cx| {
                            field.set_placeholder(tr::loaded_rows_only(), w, cx)
                        });
                    }
                    if let Some((_, input)) = &v.rename {
                        input.update(cx, |field, cx| {
                            field.set_placeholder(tr::console_title(), w, cx)
                        });
                    }
                }
                cx.notify()
            });
        }
        if translate {
            let placeholder = self.tree.placeholder();
            self.tree
                .find
                .update(cx, |field, cx| field.set_placeholder(placeholder, w, cx));
            self.reindex(cx);
        }
        self.dismiss_settings(w, cx);
        w.refresh();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Language, Preferences, Result, fs};
    #[test]
    fn preferences_round_trip_and_upgrade() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("dbhero/settings.json");
        assert_eq!(Preferences::read(&path)?, Preferences::default());
        assert_eq!(Preferences::read(&path)?.language, Language::En);
        let prefs = Preferences {
            language: Language::Ru,
            show_saved_connections: true,
            light: true,
            font_size: 19,
            compact: true,
            page_size: 500,
            indent: 4,
            uppercase: false,
            syntax_check: false,
            auto_suggest: false,
            history_size: 100,
            ..Preferences::default()
        };
        prefs.write(&path)?;
        assert_eq!(Preferences::read(&path)?, prefs);
        fs::write(&path, r#"{"language":"en"}"#)?;
        assert_eq!(
            Preferences::read(&path)?,
            Preferences {
                language: Language::En,
                ..Preferences::default()
            }
        );
        fs::write(&path, r#"{"font_size":0}"#)?;
        assert_eq!(Preferences::read(&path)?.font_size, 11);
        assert_eq!(Preferences::read(&path)?.language, Language::En);
        fs::write(
            &path,
            r#"{"indent":255, "page_size":922337, "history_size":246}"#,
        )?;
        assert_eq!(Preferences::read(&path)?, Preferences::default());
        fs::write(&path, b"{")?;
        assert!(Preferences::read(&path).is_err());
        assert_eq!(fs::read(&path)?, b"{");
        Ok(())
    }

    #[test]
    fn old_preferences_keep_sensible_styles_and_new_values_round_trip() -> Result<()> {
        use crate::results::presentation::{DateStyle, EnterAction, Grouping, TimeZone};
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("settings.json");
        fs::write(
            &path,
            r#"{"language":"ru","light":true,"history_size":10,"page_size":217}"#,
        )?;
        let mut prefs = Preferences::read(&path)?;
        assert_eq!(prefs.language, Language::Ru);
        assert_eq!(prefs.page_size, 217);
        assert!(
            prefs.light
                && prefs.motion
                && prefs.blur
                && prefs.translucent
                && prefs.editor_translucent
        );
        assert_eq!((prefs.panel_alpha(), prefs.editor_alpha()), (0.93, 0.965));
        prefs.light = false;
        assert_eq!((prefs.panel_alpha(), prefs.editor_alpha()), (0.70, 0.80));
        prefs.translucency = 1;
        prefs.editor_translucent = false;
        assert_eq!((prefs.panel_alpha(), prefs.editor_alpha()), (0.84, 1.));
        prefs.translucency = 3;
        prefs.translucent = false;
        prefs.editor_translucent = true;
        prefs.motion = false;
        prefs.blur = false;
        assert_eq!((prefs.panel_alpha(), prefs.editor_alpha()), (1., 0.72));
        prefs.grid.pager_bottom = true;
        prefs.grid.primary_desc = true;
        prefs.grid.read_only = true;
        prefs.grid.zone = TimeZone::Utc;
        prefs.grid.date = DateStyle::DayFirst;
        prefs.grid.grouping = Grouping::Space;
        prefs.grid.enter = EnterAction::NextRow;
        prefs.write(&path)?;
        assert_eq!(Preferences::read(&path)?, prefs);
        fs::write(
            &path,
            r#"{"translucency":77,"grid":{"font_size":90,"preview_chars":999999,"monospace":true}}"#,
        )?;
        let safe = Preferences::read(&path)?;
        assert_eq!(safe.translucency, 2);
        assert_eq!(safe.grid.font_size, 24);
        assert_eq!(safe.grid.preview_chars, 160);
        assert!(safe.grid.monospace && safe.grid.tab_wrap);
        Ok(())
    }
}
