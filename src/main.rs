use dbhero_core::i18n as tr;
mod admin;
mod browser;
mod builder;
#[cfg(test)]
mod caret_tests;
mod catalog;
mod commands;
mod connect;
mod designer;
mod diagram;
mod documents;
mod editor_glue;
#[cfg(test)]
mod engine_tests;
mod explain;
mod files;
mod generator;
mod grid_glue;
mod history;
mod model_export;
mod monitor;
mod parameters;
mod profiles;
mod run;
mod scope;
mod shell;
use dbhero_editor::{CompletionHost, DefinitionHost, RedisHost, ToolsHost};
use dbhero_engine::{Source, Table};
#[allow(unused_imports)]
use dbhero_grid::{
    ColumnsHost, DialogHost, EditingHost, ExportHost, ExportMenuHost, InlineHost, InspectorHost,
    JsonEditorHost, PagingHost, PlanHost, ResultsHost, SelectionHost, TableHost, TabsHost,
};
use dbhero_ui::*;
use documents::{Content, Document};
use gpui::{prelude::*, *};
use gpui_component::{
    Root, Sizable, Theme, ThemeMode, TitleBar,
    highlighter::{LanguageConfig, LanguageRegistry},
    input::{Input, InputState},
    resizable::{h_resizable, resizable_panel, v_resizable},
};
use shell::Preferences;
use std::time::Instant;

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
    language: std::sync::Arc<dbhero_editor::Index>,
    completion: dbhero_editor::Completion,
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
    export: dbhero_grid::ExportStatus,
    parameters: Option<parameters::Dialog>,
    query_builder: Option<builder::Builder>,
    model_export: Option<model_export::ModelExport>,
    generator: Option<generator::Generator>,
    definition: Option<dbhero_editor::Definition>,
    command_palette: Option<Entity<dbhero_palette::PaletteView>>,
    dialogs: motion::Layer<Self>,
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
        catalog: catalog::Prepared,
        history: history::History,
        light: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let demo = matches!(source, Source::Demo(_));
        let catalog::Prepared {
            tables,
            state: catalog,
            language,
            preferred,
        } = catalog;
        let sql = if demo {
            dbhero_engine::SAMPLE.to_owned()
        } else {
            preferred
                .map(|i| source.select(&tables[i]))
                .unwrap_or_else(|| source.dialect().default_script().to_owned())
        };
        let mut first =
            Document::console(0, tr::console_name(1), sql, source.dialect(), window, cx);
        if demo {
            let start = Instant::now();
            // A sample is a pinnable snapshot, but should not start a live
            // console session until the user actually submits a statement.
            if let Ok(sets) = dbhero_engine::console::Session::default().execute(
                &source,
                &dbhero_engine::Read {
                    limit: Preferences::current(cx).page_size,
                    ..dbhero_engine::SAMPLE.into()
                },
                &dbhero_engine::Cancel::default(),
            ) {
                first.output.publish(
                    sets.into_iter()
                        .map(|grid| dbhero_grid::Set::new(grid, start))
                        .collect(),
                    false,
                    window,
                    cx,
                );
            }
        }
        let mut s = Self {
            language,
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
            compact: Preferences::current(cx).compact,
            export: Default::default(),
            parameters: None,
            query_builder: None,
            model_export: None,
            generator: None,
            definition: None,
            command_palette: None,
            dialogs: Default::default(),
        };
        cx.subscribe_in(&cx.entity(), window, |s, _, _: &catalog::Changed, w, cx| {
            s.resume_tables(w, cx)
        })
        .detach();
        s.restore_tabs(window, cx);
        s.current = preferred;
        if let Some(i) = s.current {
            s.load_table(i, cx);
        }
        s
    }
    fn sql(&self, console: &documents::Console, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let editor = col()
            .size_full()
            .child(
                p.strip()
                    .bg(dbhero_ui::toolbar_tint(p.bar, cx))
                    .gap_1()
                    .px_1()
                    .child(self.scope_control(console, cx))
                    .children(self.stop_control(cx))
                    .when(!self.doc().busy(), |bar| {
                        bar.child(
                            p.button("run", "run", tr::run())
                                .text_color(p.blue)
                                .font_weight(FontWeight::SEMIBOLD)
                                .on_click(cx.listener(|s, _, w, cx| s.run(w, cx))),
                        )
                        .child(
                            p.button("run-script", "script", "")
                                .px_1()
                                .tooltip(|w, cx| {
                                    gpui_component::tooltip::Tooltip::new(tr::script_hint())
                                        .build(w, cx)
                                })
                                .on_click(cx.listener(|s, _, w, cx| {
                                    s.request_batch(run::Mode::Script, w, cx)
                                })),
                        )
                    })
                    .when(
                        self.source.pg() || self.source.dialect() == dbhero_editor::Dialect::Ms,
                        |bar| bar.child(self.explain_button(cx)),
                    )
                    .when(
                        !matches!(
                            self.source.dialect(),
                            dbhero_editor::Dialect::Mongo | dbhero_editor::Dialect::Redis
                        ),
                        |bar| {
                            bar.child(
                                p.button("format", "format", "")
                                    .px_1()
                                    .tooltip(|w, cx| {
                                        gpui_component::tooltip::Tooltip::new(tr::format_hint())
                                            .build(w, cx)
                                    })
                                    .on_click(cx.listener(|s, _, w, cx| s.format_sql(w, cx))),
                            )
                        },
                    )
                    .child(
                        p.button("complete", "code", "")
                            .px_1()
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new(tr::completion_hint())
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
                    .child(
                        p.button("definition", "right", "")
                            .px_1()
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new(tr::go_to_object())
                                    .build(w, cx)
                            })
                            .on_click(cx.listener(|s, _, w, cx| s.go_to_object(w, cx))),
                    )
                    .when(
                        !matches!(
                            self.source.dialect(),
                            dbhero_editor::Dialect::Mongo
                                | dbhero_editor::Dialect::Redis
                                | dbhero_editor::Dialect::Cassandra
                        ),
                        |bar| {
                            bar.child(
                                p.button("query-builder", "diagram", "")
                                    .px_1()
                                    .tooltip(|w, cx| {
                                        gpui_component::tooltip::Tooltip::new(
                                            tr::query_builder_hint(),
                                        )
                                        .build(w, cx)
                                    })
                                    .on_click(
                                        cx.listener(|s, _, w, cx| s.open_query_builder(w, cx)),
                                    ),
                            )
                        },
                    )
                    .child(
                        p.button("history", "time", tr::history())
                            .when(console.show_history, |d| {
                                d.bg(p.selected).text_color(p.blue)
                            })
                            .on_click(cx.listener(|s, _, w, cx| s.toggle_history(w, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        p.button("open-sql", "folder", "")
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new(tr::open_sql_dialog())
                                    .build(w, cx)
                            })
                            .on_click(cx.listener(|s, _, w, cx| s.open_files(false, w, cx))),
                    )
                    .child(
                        p.button("save-sql", "save", "")
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new(tr::save()).build(w, cx)
                            })
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.save_sql(s.doc().id, false, None, w, cx)
                            })),
                    ),
            )
            .when(!console.show_history, |d| {
                d.child(self.editor_input(&console.editor, cx))
            })
            .when(console.show_history, |d| {
                d.child(motion::reveal(
                    "query-history",
                    self.history_view(console, cx).bg(p.bg),
                    cx,
                ))
            });
        col().flex_1().child(
            v_resizable(("query-split", self.doc().id))
                .child(
                    resizable_panel()
                        .size(px(242.))
                        .size_range(px(110.)..px(1400.))
                        .child(editor),
                )
                .child(resizable_panel().child(div().size_full().bg(p.bg).child(self.results(cx)))),
        )
    }
}
impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let engine = if let Source::Postgres(profile) = &self.source {
            format!("PostgreSQL · {}", profile.mode().name())
        } else {
            self.language.native.label().to_string()
        };
        let content = {
            if self.doc().diagram().is_some() {
                self.sync_diagram(w, cx);
            }
            let page = match &self.doc().content {
                Content::Sql(console) => self.sql(console, cx),
                Content::PlanFile(_) => self
                    .plan_panel(
                        p.strip()
                            .child(glyph("schema"))
                            .child(bold(tr::ms_plan_title())),
                        cx,
                    )
                    .track_focus(&self.doc().output.grid_focus),
                Content::Monitor(view) => self.monitor_page(view, cx),
                Content::Diagram(view) => self.diagram_page(view, cx),
                Content::Table { index, page } => self.table_page(*index, *page, cx),
                Content::Designer(designer) => self.designer_page(designer, cx),
            };
            col().flex_1().child(self.tabs(cx)).child(
                col()
                    .id(("document", self.doc().id))
                    .flex_1()
                    .when(!self.doc().is_sql(), |v| v.bg(p.bg))
                    .child(page),
            )
        };
        let builder = self.query_builder_dialog(w, cx);
        let generator = self.generator_dialog(w, cx);
        let panel = self
            .edit_dialog(cx)
            .or_else(|| self.definition_view(cx))
            .or_else(|| self.parameter_dialog(cx))
            .or(builder)
            .or_else(|| self.model_export_dialog(cx))
            .or(generator);
        let body = col()
            .relative()
            .size_full()
            .child(content)
            .children(self.completion_menu(w, cx))
            .child(
                row()
                    .h(px(28.))
                    .flex_none()
                    .bg(dbhero_ui::panel_tint(p.panel, cx))
                    .border_t_1()
                    .border_color(p.line)
                    .px_3()
                    .text_xs()
                    .child(div().rounded_full().bg(p.good).size(px(7.)))
                    .child(if self.doc().output.writing() {
                        tr::edit_progress()
                    } else if self.doc().output.editing() {
                        tr::edit_active()
                    } else if self.doc().busy() {
                        tr::executing()
                    } else if self.doc().is_sql() {
                        match self.doc().session_status() {
                            Some(state) if state.transaction => tr::console_transaction(),
                            Some(state) => state.showplan.unwrap_or_else(|| tr::console_live()),
                            None => tr::console_idle(),
                        }
                    } else if self.doc().is_designer() {
                        tr::table_designer()
                    } else if matches!(self.source, Source::Demo(_)) {
                        tr::demo()
                    } else if self.editable_table(cx) {
                        tr::edit_manual()
                    } else {
                        tr::read_only()
                    })
                    .when(
                        !self.doc().busy() && self.doc().session_status().is_some(),
                        |bar| {
                            bar.child(
                                p.button("disconnect-console", "close", tr::console_disconnect())
                                    .text_color(p.muted)
                                    .on_click(
                                        cx.listener(|s, _, w, cx| s.disconnect_console(w, cx)),
                                    ),
                            )
                        },
                    )
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(format!("{engine}    /    UTF-8")),
                    )
                    .child(self.export_status(cx))
                    .when(self.history.failed, |bar| {
                        bar.child(div().text_color(p.bad).child(tr::autosave_off()))
                    })
                    .child(
                        p.button("manager", "db", tr::connections())
                            .on_click(cx.listener(Self::open_connections)),
                    ),
            )
            .children(self.export_menu(cx));
        self.dialogs
            .stack(body, panel, w, cx)
            .text_color(p.text)
            .font_family(gpui_component::Theme::global(cx).font_family.clone())
            .text_size(px(13.))
            .track_focus(&self.tree_focus)
            .capture_key_down(cx.listener(Self::shortcut))
    }
}
fn set_theme(light: bool, font_size: u8, cx: &mut App) {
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
    let family = dbhero_ui::system_font(cx);
    let popover = dbhero_ui::popup_tint(p.panel, cx);
    let t = Theme::global_mut(cx);
    t.font_family = family;
    t.colors.background = p.bg.into();
    t.colors.foreground = p.text.into();
    t.colors.border = p.line.into();
    t.colors.input = if light { rgb(0xc8d4e4) } else { p.line }.into();
    t.colors.drag_border = p.blue.into();
    t.colors.ring = p.blue.into();
    t.colors.accent = p.selected.into();
    t.colors.accent_foreground = p.text.into();
    t.colors.popover = popover.into();
    t.colors.popover_foreground = p.text.into();
    t.colors.muted_foreground = p.muted.into();
    t.colors.primary = rgb(0x236ac8).into();
    t.colors.primary_hover = rgb(0x1e5eb6).into();
    t.colors.primary_active = rgb(0x164e9b).into();
    t.colors.primary_foreground = rgb(0xffffff).into();
    t.colors.switch = rgb(if light { 0x8b96a1 } else { 0x586371 }).into();
    t.colors.switch_thumb = rgb(0xffffff).into();
    t.colors.secondary = p.bar.into();
    t.colors.secondary_foreground = p.text.into();
    t.colors.secondary_hover = p.hover.into();
    t.colors.secondary_active = p.selected.into();
    let style = &mut std::sync::Arc::make_mut(&mut t.highlight_theme).style;
    dbhero_ui::syntax_colors(&mut style.syntax, light);
    style.editor_background = Some(p.bg.into());
    style.editor_active_line = Some(
        if light {
            rgba(0x287ee812)
        } else {
            rgba(0x8ec1ff16)
        }
        .into(),
    );
    t.mono_font_family = dbhero_ui::code_font().into();
    t.mono_font_size = px(font_size.into());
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
        cx.new(|cx| Root::new(view, window, cx).transparent_background())
    })?;
    Ok(())
}

fn init_components(cx: &mut App) {
    gpui_component::init(cx);
    dbhero_editor::init(cx);
    designer::init(cx);
    dbhero_grid::init(cx);
    #[cfg(target_os = "linux")]
    dbhero_ui::select_code_font(cx);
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
    // Only highlight command words and arguments. Redis commands are encoded as RESP.
    LanguageRegistry::singleton().register(
        "redis",
        &LanguageConfig::new(
            "redis",
            tree_sitter_bash::LANGUAGE.into(),
            vec![],
            tree_sitter_bash::HIGHLIGHT_QUERY,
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
}

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!("DB Hero {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    dbhero_engine::logging::init();
    dbhero_engine::tls::init();
    Application::new().with_assets(Icons).run(|cx| {
        init_components(cx);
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
