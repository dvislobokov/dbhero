//! Command palette entries and the actions they run.
use super::*;
use dbhero_editor::Dialect::{Mongo, Redis};
use dbhero_palette::Command;
use shell::{ShellAction, ShellRequest};

fn hint(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("Ctrl", "⌘")
    } else {
        keys.to_owned()
    }
}

impl Workspace {
    fn palette_commands(&self) -> Vec<Command> {
        let d = self.source.dialect();
        let sql = self.doc().is_sql();
        let mut list = vec![
            Command::new("new-console", tr::new_console(), "plus")
                .hint(hint("Ctrl+T"))
                .keywords("query tab"),
            Command::new("connections", tr::connections(), "db")
                .keywords("database connect profile"),
            Command::new("open-sql", tr::open_sql_dialog(), "folder")
                .hint(hint("Ctrl+O"))
                .keywords("sqlplan showplan xml mssql"),
        ];
        if sql {
            list.push(
                Command::new("run", tr::run(), "run")
                    .hint(hint("Ctrl+Enter"))
                    .keywords("execute query"),
            );
            list.push(
                Command::new("run-script", tr::palette_run_script(), "script")
                    .hint(hint("Ctrl+Shift+Enter"))
                    .keywords("execute all"),
            );
            if self.doc().busy() {
                list.push(Command::new("stop", tr::stop_query(), "stop").hint("Esc"));
            } else if d == dbhero_editor::Dialect::Ms {
                list.push(
                    Command::new("ms-estimate", tr::ms_estimate(), "schema")
                        .keywords("execution plan explain showplan mssql"),
                );
                list.push(
                    Command::new("ms-actual", tr::ms_actual(), "activity")
                        .keywords("execution plan statistics xml mssql"),
                );
            }
            list.push(Command::new("save-sql", tr::save_sql(), "save").hint(hint("Ctrl+S")));
            list.push(
                Command::new("save-sql-as", tr::save_sql_as(), "save").hint(hint("Ctrl+Shift+S")),
            );
            if self.language.native.can_format() {
                list.push(
                    Command::new("format-sql", tr::palette_format(), "format")
                        .hint(hint("Ctrl+Alt+L"))
                        .keywords("beautify indent"),
                );
            }
            list.push(Command::new("go-to-object", tr::palette_definition(), "right").hint("F12"));
            if !matches!(d, Mongo | Redis) {
                list.push(
                    Command::new("query-builder", tr::query_builder(), "diagram")
                        .keywords("select join visual"),
                );
            }
            list.push(
                Command::new("history", tr::history(), "time")
                    .hint(hint("Ctrl+Alt+H"))
                    .keywords("log recent queries"),
            );
            list.push(Command::new("rename", tr::rename(), "pencil"));
            list.push(Command::new("duplicate", tr::duplicate(), "copy"));
        }
        if self.catalog.monitoring.available() {
            list.push(
                Command::new("monitor", tr::palette_monitor(), "activity")
                    .keywords("server performance sessions"),
            );
        }
        if !matches!(d, Mongo | Redis) {
            list.push(
                Command::new("er-diagram", tr::er_diagram(), "diagram")
                    .keywords("schema relations"),
            );
        }
        list.push(
            Command::new(
                "toggle-theme",
                tr::theme(),
                if self.light { "moon" } else { "sun" },
            )
            .keywords("dark light appearance"),
        );
        list.push(
            Command::new("settings", tr::settings(), "settings")
                .hint(hint("Ctrl+,"))
                .keywords("preferences options"),
        );
        list.push(
            Command::new("density", tr::palette_density(), "density")
                .keywords("compact rows layout"),
        );
        list.push(Command::new("close-tab", tr::close_tab(), "close").hint(hint("Ctrl+W")));
        list.push(Command::new(
            "pin",
            if self.doc().pinned {
                tr::unpin()
            } else {
                tr::pin()
            },
            "pin",
        ));
        list
    }

    pub(crate) fn open_command_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.is_some() {
            return;
        }
        let commands = self.palette_commands();
        let view = cx.new(|cx| {
            let mut view = dbhero_palette::PaletteView::new(
                tr::palette_placeholder(),
                tr::palette_empty(),
                w,
                cx,
            );
            view.set_commands(commands, cx);
            view
        });
        view.update(cx, |v, cx| v.focus(w, cx));
        cx.subscribe_in(
            &view,
            w,
            |s, _, event: &dbhero_palette::Event, w, cx| match event {
                dbhero_palette::Event::Run(id) => {
                    let id = id.to_string();
                    s.close_command_palette(w, cx);
                    s.run_palette_command(&id, w, cx);
                }
                dbhero_palette::Event::Dismiss => s.close_command_palette(w, cx),
            },
        )
        .detach();
        self.command_palette = Some(view);
        cx.notify();
    }

    pub(crate) fn close_command_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.take().is_some()
            && let Some(console) = self.doc_mut().sql_mut()
        {
            console.editor.update(cx, |v, cx| v.focus(w, cx));
        }
        cx.notify();
    }

    fn run_palette_command(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        match id {
            "new-console" => self.new_console(w, cx),
            "connections" => cx.emit(shell::OpenConnections),
            "open-sql" => self.open_files(false, w, cx),
            "run" => self.request_batch(run::Mode::Current, w, cx),
            "ms-estimate" | "ms-actual" if self.source.dialect() == dbhero_editor::Dialect::Ms => {
                self.request_batch(run::Mode::Plan(id == "ms-actual"), w, cx)
            }
            "run-script" => self.request_batch(run::Mode::Script, w, cx),
            "stop" => self.stop_job(cx),
            "save-sql" => self.save_sql(self.doc().id, false, None, w, cx),
            "save-sql-as" => self.save_sql(self.doc().id, true, None, w, cx),
            "format-sql" => self.format_sql(w, cx),
            "go-to-object" => self.go_to_object(w, cx),
            "query-builder" => self.open_query_builder(w, cx),
            "history" => self.toggle_history(w, cx),
            "rename" => self.command(self.doc().id, documents::Command::Rename, w, cx),
            "duplicate" => self.command(self.doc().id, documents::Command::Duplicate, w, cx),
            "monitor" => self.open_monitor(None, w, cx),
            "er-diagram" => self.open_diagram(dbhero_engine::diagram::Scope::Database, w, cx),
            "toggle-theme" => cx.emit(ShellRequest(ShellAction::ToggleTheme)),
            "settings" => cx.emit(ShellRequest(ShellAction::OpenSettings)),
            "density" => {
                self.compact = !self.compact;
                cx.notify();
            }
            "close-tab" => self.close_doc(self.doc().id, w, cx),
            "pin" => self.command(self.doc().id, documents::Command::Pin, w, cx),
            _ => {}
        }
    }
}
