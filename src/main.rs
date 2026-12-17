mod browser;
#[cfg(test)]
mod caret_tests;
mod catalog;
mod connect;
mod db;
mod documents;
mod editor;
mod explain;
mod export;
mod files;
mod history;
mod logging;
mod profiles;
mod results;
mod shell;
mod ui;
use db::{Source, Table};
use documents::{Content, Document};
use gpui::{prelude::*, *};
use gpui_component::{
    Root, Sizable, Theme, ThemeMode, TitleBar,
    highlighter::{LanguageConfig, LanguageRegistry},
    input::{Input, InputState},
    resizable::{h_resizable, resizable_panel, v_resizable},
};
use std::time::Instant;
use ui::*;

#[derive(PartialEq, Eq, Clone, Copy, serde::Serialize, serde::Deserialize)]
enum Page {
    Data,
    Structure,
    Ddl,
}
struct Workspace {
    source: Source,
    tables: Vec<Table>,
    catalog: catalog::State,
    language: std::sync::Arc<editor::Index>,
    completion: editor::Completion,
    current: Option<usize>,
    docs: Vec<Document>,
    history: history::History,
    active: usize,
    next_id: usize,
    next_console: usize,
    tab_scroll: ScrollHandle,
    rename: Option<(usize, Entity<InputState>)>,
    tree_focus: FocusHandle,
    light: bool,
    compact: bool,
    export: results::ExportStatus,
}
fn input(
    placeholder: &str,
    value: &str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder.to_owned())
            .default_value(value.to_owned())
    });
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    input
}
impl Workspace {
    fn palette(&self) -> Palette {
        Palette::new(self.light)
    }
    fn new(
        source: Source,
        catalog: db::Catalog,
        history: history::History,
        light: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let demo = matches!(source, Source::Demo);
        let db::Catalog { tables, schemas } = catalog;
        let catalog = catalog::State::new(schemas, &tables, source.pg());
        let sql = if demo {
            db::SAMPLE.to_owned()
        } else {
            tables
                .iter()
                .find(|t| t.name == "customers")
                .or_else(|| tables.first())
                .map(Table::sql)
                .unwrap_or_else(|| "SELECT 1;".to_owned())
        };
        let mut first = Document::console(0, "Консоль 1".into(), sql, window, cx);
        if demo {
            let start = Instant::now();
            first.output.sql = db::SAMPLE.into();
            first.output.complete(source.query(db::SAMPLE), start);
        }
        let mut s = Self {
            language: editor::Index::new(&source, &tables, &catalog),
            completion: Default::default(),
            source,
            tables,
            catalog,
            current: None,
            docs: vec![first],
            history,
            active: 0,
            next_id: 1,
            next_console: 2,
            tab_scroll: ScrollHandle::new(),
            rename: None,
            tree_focus: cx.focus_handle(),
            light,
            compact: false,
            export: Default::default(),
        };
        s.restore_tabs(window, cx);
        s.current = s
            .tables
            .iter()
            .position(|t| t.name == "customers")
            .or_else(|| (!s.tables.is_empty()).then_some(0));
        if let Some(i) = s.current {
            s.load_table(i, cx);
        }
        s
    }
    fn sql(&self, console: &documents::Console, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let dialect = console.dialect.unwrap_or(self.language.native);
        let live = dialect == self.language.native;
        let editor = col()
            .size_full()
            .child(
                p.strip()
                    .gap_1()
                    .px_1()
                    .child(self.dialect_menu(dialect, cx))
                    .when(!live, |bar| {
                        bar.child(div().text_xs().text_color(p.muted).child("Без выполнения"))
                    })
                    .when(live, |bar| {
                        bar.child(
                            p.button(
                                "run",
                                "run",
                                if self.doc().busy {
                                    "Выполняется…"
                                } else {
                                    "Выполнить"
                                },
                            )
                            .text_color(p.blue)
                            .font_weight(FontWeight::SEMIBOLD)
                            .on_click(cx.listener(|s, _, w, cx| s.run(w, cx))),
                        )
                    })
                    .when(live && self.source.pg(), |bar| {
                        bar.child(self.explain_button(cx))
                    })
                    .child(
                        p.button("complete", "code", "")
                            .px_1()
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new("Подсказки · Ctrl+Space")
                                    .build(w, cx)
                            })
                            .on_click(cx.listener(|s, _, w, cx| {
                                if let Some(c) = s.doc_mut().sql_mut() {
                                    c.show_history = false;
                                    s.request_completion(w, cx);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(p.button("history", "time", "История").on_click(cx.listener(
                        |s, _, _, cx| {
                            if let Some(c) = s.doc_mut().sql_mut() {
                                c.show_history = !c.show_history;
                            }
                            cx.notify()
                        },
                    )))
                    .child(div().flex_1())
                    .child(
                        p.button("open-sql", "folder", "Открыть")
                            .on_click(cx.listener(|s, _, w, cx| s.open_files(false, w, cx))),
                    )
                    .child(p.button("save-sql", "save", "Сохранить").on_click(
                        cx.listener(|s, _, w, cx| s.save_sql(s.doc().id, false, None, w, cx)),
                    )),
            )
            .when(!console.show_history, |d| {
                d.child(self.editor_input(&console.editor, cx))
            })
            .when(console.show_history, |d| {
                d.child(
                    col()
                        .id("hist")
                        .overflow_y_scroll()
                        .p_2()
                        .when(console.history.is_empty(), |d| {
                            d.child("Здесь появятся выполненные запросы")
                        })
                        .children(console.history.iter().enumerate().rev().map(|(i, sql)| {
                            p.button(("hist", i), "time", sql.replace('\n', " "))
                                .truncate()
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if let Some(c) = s.doc_mut().sql_mut() {
                                        c.editor.update(cx, |v, cx| {
                                            v.set_value(c.history[i].clone(), w, cx)
                                        });
                                        c.show_history = false;
                                    }
                                    cx.notify()
                                }))
                        })),
                )
            });
        if !live {
            return col().flex_1().child(editor);
        }
        col().flex_1().child(
            v_resizable(("query-split", self.doc().id))
                .child(
                    resizable_panel()
                        .size(px(242.))
                        .size_range(px(110.)..px(1400.))
                        .child(editor),
                )
                .child(resizable_panel().child(self.results(cx))),
        )
    }
}
impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let engine = if let Source::Postgres(profile) = &self.source {
            format!("PostgreSQL · {}", profile.mode().name())
        } else {
            "SQLite".to_string()
        };
        let content = {
            let page = match &self.doc().content {
                Content::Sql(console) => self.sql(console, cx),
                Content::Table { index, page } => self.table_page(*index, *page, cx),
            };
            col()
                .flex_1()
                .child(self.tabs(cx))
                .child(col().id(("document", self.doc().id)).flex_1().child(page))
        };
        col()
            .size_full()
            .font_family("Segoe UI")
            .text_size(px(13.))
            .bg(p.bg)
            .text_color(p.text)
            .track_focus(&self.tree_focus)
            .capture_key_down(cx.listener(Self::shortcut))
            .child(content)
            .children(self.completion_menu(w, cx))
            .child(
                row()
                    .h(px(28.))
                    .flex_none()
                    .bg(p.panel)
                    .border_t_1()
                    .border_color(p.line)
                    .px_3()
                    .text_xs()
                    .child(div().rounded_full().bg(p.good).size(px(7.)))
                    .child(if self.doc().busy {
                        "Выполнение…"
                    } else if matches!(self.source, Source::Demo) {
                        "Демобаза"
                    } else {
                        "Только чтение"
                    })
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(format!("{engine}    /    UTF-8")),
                    )
                    .child(self.export_status(cx))
                    .when(self.history.failed, |bar| {
                        bar.child(
                            div()
                                .text_color(p.bad)
                                .child("Автосохранение вкладок недоступно"),
                        )
                    })
                    .child(
                        p.button("manager", "db", "Подключения")
                            .on_click(cx.listener(Self::open_connections)),
                    ),
            )
    }
}
fn set_theme(light: bool, cx: &mut App) {
    Theme::change(
        if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        },
        None,
        cx,
    );
    let p = Palette::new(light);
    let t = Theme::global_mut(cx);
    t.colors.background = p.bg.into();
    t.colors.foreground = p.text.into();
    t.colors.border = p.line.into();
    t.mono_font_family = "Consolas".into();
    t.mono_font_size = px(15.);
}
fn open_main_window(cx: &mut App) -> anyhow::Result<()> {
    let opts = WindowOptions {
        app_id: Some("db-hero".into()),
        titlebar: Some(TitleBar::title_bar_options()),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1240.), px(800.)),
            cx,
        ))),
        window_min_size: Some(size(px(940.), px(620.))),
        ..Default::default()
    };
    cx.open_window(opts, move |window, cx| {
        window.set_window_title("DB Hero");
        let view = cx.new(|cx| shell::Shell::new(window, cx));
        let shell = view.downgrade();
        window.on_window_should_close(cx, move |w, cx| {
            shell
                .update(cx, |s, cx| s.should_close(w, cx))
                .unwrap_or(true)
        });
        cx.new(|cx| Root::new(view, window, cx))
    })?;
    Ok(())
}

fn main() {
    logging::init();
    Application::new().with_assets(Icons).run(|cx| {
        gpui_component::init(cx);
        LanguageRegistry::singleton().register(
            "sql",
            &LanguageConfig::new(
                "sql",
                tree_sitter_sequel::LANGUAGE.into(),
                vec![],
                tree_sitter_sequel::HIGHLIGHTS_QUERY,
                "",
                "",
            ),
        );
        LanguageRegistry::singleton().register(
            "javascript",
            &LanguageConfig::new(
                "javascript",
                tree_sitter_javascript::LANGUAGE.into(),
                vec![],
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                "",
                "",
            ),
        );
        set_theme(false, cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                tracing::info!("Закрытие DB Hero");
                cx.quit()
            }
        })
        .detach();
        open_main_window(cx).expect("Не удалось открыть DB Hero");
        tracing::info!("Окно готово");
        cx.activate(true)
    });
}
