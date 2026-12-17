use super::*;
use crate::i18n::Language;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    language: Language,
    pub(super) light: bool,
    font_size: u8,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Language::Ru,
            light: false,
            font_size: 15,
        }
    }
}

impl Preferences {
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
        self.language.activate();
        set_theme(self.light, self.font_size, cx);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    General,
    Appearance,
    Editor,
}

pub(super) struct Dialog {
    draft: Preferences,
    tab: Tab,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    error: Option<String>,
}

impl Shell {
    pub(super) fn open_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.manager.is_some() || self.settings.is_some() {
            return;
        }
        let previous = w.focused(cx);
        let focus = cx.focus_handle();
        self.sessions[self.active]
            .view
            .update(cx, |v, cx| v.dismiss_completion(cx));
        w.focus(&focus);
        self.settings = Some(Dialog {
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
            if let Some(previous) = dialog.previous {
                w.focus(&previous);
            } else {
                w.blur();
            }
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
            match k.key.as_str() {
                "escape" => self.dismiss_settings(w, cx),
                "enter" => self.save_settings(dialog.draft, w, cx),
                _ => {}
            }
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
        let translate = draft.language != self.preferences.language;
        self.settings_unreadable = false;
        self.preferences = draft;
        draft.apply(cx);
        for session in &self.sessions {
            session.view.update(cx, |v, cx| {
                v.light = draft.light;
                if translate {
                    for doc in &v.docs {
                        doc.output
                            .filter
                            .update(cx, |field, cx| field.set_placeholder(tr::filter(), w, cx));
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
            self.tree.find.update(cx, |field, cx| {
                field.set_placeholder(tr::search_objects(), w, cx)
            });
            self.reindex(cx);
        }
        self.dismiss_settings(w, cx);
        w.refresh();
        cx.notify();
    }
}

impl Dialog {
    pub(super) fn render(&self, p: Palette, cx: &mut Context<Shell>) -> Div {
        let mut tabs = row().gap_1().px_4().border_b_1().border_color(p.line);
        for (tab, icon, name) in [
            (Tab::General, "settings", tr::general()),
            (Tab::Appearance, "sun", tr::appearance()),
            (Tab::Editor, "code", tr::editor()),
        ] {
            tabs = tabs.child(
                p.button(("settings-tab", tab as usize), icon, name)
                    .h(px(38.))
                    .rounded_none()
                    .when(self.tab == tab, |d| {
                        d.text_color(p.blue).border_b_2().border_color(p.blue)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(dialog) = &mut s.settings {
                            dialog.tab = tab;
                            cx.notify();
                        }
                    })),
            );
        }

        let choice = |idx: usize, label: &'static str, value: Preferences| {
            let selected = self.draft == value;
            p.button(("setting", idx), "", label)
                .h(px(34.))
                .px_3()
                .border_1()
                .border_color(if selected { p.blue } else { p.line })
                .when(selected, |d| {
                    d.bg(p.selected)
                        .text_color(p.blue)
                        .child(glyph("check").text_color(p.blue))
                })
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(dialog) = &mut s.settings {
                        dialog.draft = value;
                        cx.notify();
                    }
                }))
        };
        let mut content = col().p_5().gap_3().flex_1();
        content = match self.tab {
            Tab::General => content.child(bold(tr::language())).child(row().children(
                Language::ALL.into_iter().enumerate().map(|(i, language)| {
                    choice(
                        i,
                        language.name(),
                        Preferences {
                            language,
                            ..self.draft
                        },
                    )
                }),
            )),
            Tab::Appearance => content.child(bold(tr::theme())).child(
                row()
                    .child(choice(
                        0,
                        tr::dark(),
                        Preferences {
                            light: false,
                            ..self.draft
                        },
                    ))
                    .child(choice(
                        1,
                        tr::light(),
                        Preferences {
                            light: true,
                            ..self.draft
                        },
                    )),
            ),
            Tab::Editor => {
                let adjust = |id, icon, delta: i8| {
                    p.button(id, icon, "")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(dialog) = &mut s.settings {
                                dialog.draft.font_size = dialog
                                    .draft
                                    .font_size
                                    .saturating_add_signed(delta)
                                    .clamp(11, 28);
                                cx.notify();
                            }
                        }))
                };
                content
                    .child(
                        row()
                            .child(bold(tr::font_size()))
                            .child(div().flex_1())
                            .child(adjust("font-minus", "min", -1))
                            .child(format!("{} px", self.draft.font_size))
                            .child(adjust("font-plus", "plus", 1)),
                    )
                    .child(
                        row()
                            .p_3()
                            .rounded_md()
                            .bg(p.bg)
                            .font_family("Consolas")
                            .text_size(px(self.draft.font_size.into()))
                            .child(div().text_color(p.blue).child("SELECT"))
                            .child("id, name FROM customers;"),
                    )
            }
        };
        let draft = self.draft;
        let panel =
            col()
                .w(px(552.))
                .h(px(346.))
                .max_w_full()
                .max_h_full()
                .bg(p.panel)
                .border_1()
                .border_color(p.line)
                .rounded_lg()
                .overflow_hidden()
                .child(
                    row()
                        .px_4()
                        .h(px(54.))
                        .child(bold(tr::settings()).text_lg())
                        .child(div().flex_1())
                        .child(
                            p.button("close-settings", "close", "")
                                .on_click(cx.listener(|s, _, w, cx| s.dismiss_settings(w, cx))),
                        ),
                )
                .child(tabs)
                .child(content)
                .when_some(self.error.clone(), |d, e| {
                    d.child(div().px_4().pb_2().text_color(p.bad).line_clamp(2).child(e))
                })
                .child(
                    row()
                        .border_t_1()
                        .border_color(p.line)
                        .bg(p.bar)
                        .px_4()
                        .py_3()
                        .justify_end()
                        .child(
                            p.button("cancel-settings", "", tr::cancel())
                                .on_click(cx.listener(|s, _, w, cx| s.dismiss_settings(w, cx))),
                        )
                        .child(p.primary_button("save-settings", tr::save()).on_click(
                            cx.listener(move |s, _, w, cx| s.save_settings(draft, w, cx)),
                        )),
                );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000077))
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .child(panel)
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
        let prefs = Preferences {
            language: Language::En,
            light: true,
            font_size: 19,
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
        fs::write(&path, b"{")?;
        assert!(Preferences::read(&path).is_err());
        assert_eq!(fs::read(&path)?, b"{");
        Ok(())
    }
}
