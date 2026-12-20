use super::*;
use anyhow::Context as _;
use dbhero_core::i18n as tr;
use dbhero_engine::drivers::Engine as Driver;
use dbhero_engine::pg::{self, Mode};
use dbhero_engine::server::{Engine, Options as ServerOptions, Tls};
use gpui_component::input::InputEvent;
use postgres::config::ChannelBinding;
use profiles::{Binding, Client, Profile, Secrets, Settings};
use shell::ManagerEvent;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    File,
    Host,
    Port,
    Database,
    User,
    Password,
    Ca,
    Cert,
    Key,
    Pfx,
    KeyPassword,
    Address,
    Application,
    ConnectTimeout,
    Statement,
    Keepalive,
    Name,
    AuthSource,
}
use Field::*;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Tls,
    Advanced,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClientCert {
    Off,
    Pem,
    Pfx,
}
struct Form {
    driver: usize,
    /// Index into `dbhero_engine::drivers::PRESETS` when a compatible database is selected.
    preset: Option<usize>,
    windows_auth: bool,
    shared_memory: bool,
    fields: Vec<Entity<InputState>>,
    tab: Tab,
    mode: Mode,
    identity: ClientCert,
    sni: bool,
    binding: ChannelBinding,
    pub message: String,
    error: bool,
}
fn driver_name(id: usize) -> &'static str {
    match id {
        0 => tr::demo(),
        1 => "SQLite",
        2 => "PostgreSQL",
        3 => "MySQL",
        4 => "SQL Server",
        6 => "MariaDB",
        10 => "DuckDB",
        _ => Driver::from_id(id).map_or("", |d| d.info().name),
    }
}

impl Form {
    fn new(w: &mut Window, cx: &mut Context<Manager>) -> Self {
        let defaults = pg::Options::default();
        let mut fields = Vec::new();
        for (key, placeholder, value) in [
            (File, tr::file_path(), String::new()),
            (Host, tr::server_name(), defaults.host),
            (Port, tr::port(), defaults.port.to_string()),
            (Database, tr::database(), defaults.db),
            (User, tr::username(), String::new()),
            (Password, tr::password(), String::new()),
            (Ca, tr::system_ca(), String::new()),
            (Cert, tr::cert_chain(), String::new()),
            (Key, tr::pem_key(), String::new()),
            (Pfx, tr::pfx_container(), String::new()),
            (KeyPassword, tr::if_set(), String::new()),
            (Address, tr::resolve_host(), String::new()),
            (Application, tr::app_name(), defaults.app_name),
            (
                ConnectTimeout,
                tr::seconds(),
                defaults.connect_timeout.to_string(),
            ),
            (
                Statement,
                tr::milliseconds(),
                defaults.statement_timeout.to_string(),
            ),
            (Keepalive, tr::seconds(), defaults.keepalive.to_string()),
            (Name, tr::use_db_name(), String::new()),
            (AuthSource, "admin", "admin".into()),
        ] {
            debug_assert_eq!(fields.len(), key as usize);
            let input = cx.new(|cx| {
                InputState::new(w, cx)
                    .masked(matches!(key, Password | KeyPassword))
                    .placeholder(placeholder)
                    .default_value(value)
            });
            cx.subscribe(&input, |s, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) && !s.busy && !s.form.message.is_empty() {
                    s.form.message.clear();
                    cx.notify()
                }
            })
            .detach();
            fields.push(input)
        }
        Self {
            fields,
            driver: 2,
            preset: None,
            windows_auth: false,
            shared_memory: false,
            tab: Tab::General,
            mode: defaults.mode,
            identity: ClientCert::Off,
            sni: defaults.sni,
            binding: defaults.binding,
            message: String::new(),
            error: false,
        }
    }
    fn title(&self) -> &'static str {
        self.preset.map_or_else(
            || driver_name(self.driver),
            |i| dbhero_engine::drivers::PRESETS[i].name,
        )
    }
    fn field(&self, key: Field) -> &Entity<InputState> {
        &self.fields[key as usize]
    }
    fn draft(&self, cx: &App) -> anyhow::Result<Option<(Profile, Secrets)>> {
        let val = |key| self.field(key).read(cx).value().to_string();
        let text = |key| val(key).trim().to_owned();
        let mut name = text(Name);
        let mut secrets = Secrets::default();
        let settings = match self.driver {
            0 => return Ok(None),
            driver @ (1 | 10) => {
                let file = std::path::PathBuf::from(text(File));
                anyhow::ensure!(
                    !file.as_os_str().is_empty(),
                    if driver == 1 {
                        tr::choose_sqlite()
                    } else {
                        tr::choose_duckdb()
                    }
                );
                if name.is_empty() {
                    name = file
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                }
                if driver == 1 {
                    Settings::Sqlite { file }
                } else {
                    Settings::Duckdb { file }
                }
            }
            2 => {
                secrets.user = text(User);
                secrets.password = val(Password);
                let client = match (self.mode, self.identity) {
                    (Mode::Disable, _) | (_, ClientCert::Off) => Client::None,
                    (_, ClientCert::Pem) => Client::Pem {
                        cert: text(Cert).into(),
                        key: text(Key).into(),
                    },
                    (_, ClientCert::Pfx) => Client::Pfx {
                        file: text(Pfx).into(),
                    },
                };
                if !matches!(client, Client::None) {
                    secrets.key_password = val(KeyPassword);
                }
                let ca = text(Ca);
                let addr = text(Address);
                if name.is_empty() {
                    name = format!("{} @ {}", text(Database), text(Host));
                }
                Settings::Postgres {
                    host: text(Host),
                    port: text(Port).parse().context(tr::check_port())?,
                    database: text(Database),
                    ssl_mode: self.mode,
                    client,
                    sni: self.sni,
                    ca: (!ca.is_empty() && self.mode != Mode::Disable).then(|| ca.into()),
                    hostaddr: if addr.is_empty() {
                        None
                    } else {
                        Some(addr.parse().context(tr::invalid_ip())?)
                    },
                    application: text(Application),
                    connect_timeout: text(ConnectTimeout).parse().context(tr::check_timeout())?,
                    statement_timeout: text(Statement).parse().context(tr::check_query_timeout())?,
                    keepalive: text(Keepalive).parse().context(tr::check_keepalive())?,
                    channel_binding: match self.binding {
                        ChannelBinding::Disable => Binding::Disable,
                        ChannelBinding::Require => Binding::Require,
                        _ => Binding::Prefer,
                    },
                }
            }
            driver => {
                let engine = Engine::from_id(driver);
                let external = Driver::from_id(driver);
                if !self.windows_auth {
                    secrets.user = text(User);
                    secrets.password = val(Password);
                }
                let ca = text(Ca);
                let tls = match self.mode {
                    _ if self.shared_memory => Tls::Disable,
                    Mode::Require => Tls::Require,
                    Mode::Disable => Tls::Disable,
                    _ => Tls::VerifyFull,
                };
                if name.is_empty() {
                    let mut label = text(Database);
                    if label.is_empty() && engine == Some(Engine::Ms) {
                        label = "SQL Server".into();
                    } else if label.is_empty()
                        && let Some(driver) = external
                    {
                        label = driver.database().into();
                    }
                    name = format!("{label} @ {}", text(Host));
                }
                let options = ServerOptions {
                    host: text(Host),
                    port: if self.shared_memory {
                        engine.context(tr::driver_unavailable())?.port()
                    } else {
                        text(Port).parse().context(tr::check_port())?
                    },
                    windows_auth: self.windows_auth,
                    shared_memory: self.shared_memory,
                    database: text(Database),
                    tls,
                    ca: (tls == Tls::VerifyFull && !ca.is_empty()).then(|| ca.into()),
                    connect_timeout: text(ConnectTimeout).parse().context(tr::check_timeout())?,
                    statement_timeout: text(Statement).parse().context(tr::check_query_timeout())?,
                };
                Settings::from_network(driver, options, &text(AuthSource))?
            }
        };
        let mut profile = Profile::new(name, settings);
        profile.preset = self
            .preset
            .map(|i| dbhero_engine::drivers::PRESETS[i].slug.to_owned());
        Ok(Some((profile, secrets)))
    }

    fn from_profile(
        profile: &Profile,
        secrets: Secrets,
        w: &mut Window,
        cx: &mut Context<Manager>,
    ) -> Self {
        let mut f = Self::new(w, cx);
        let mut set = |key, value: String| {
            f.fields[key as usize].update(cx, |v, cx| v.set_value(value, w, cx))
        };
        set(Name, profile.name.clone());
        f.driver = profile.driver();
        f.preset = profile.preset.as_deref().and_then(|slug| {
            dbhero_engine::drivers::PRESETS
                .iter()
                .position(|p| p.slug == slug)
        });
        if let Some(i) = f.preset {
            f.driver = dbhero_engine::drivers::PRESETS[i].driver;
        }
        if let Some((o, auth_source)) = profile.settings.network() {
            if let Some(auth_source) = auth_source {
                set(AuthSource, auth_source.to_owned());
            }
            f.windows_auth = o.windows_auth;
            f.shared_memory = o.shared_memory;
            set(Host, o.host.clone());
            set(Port, o.port.to_string());
            set(Database, o.database.clone());
            set(User, secrets.user.clone());
            set(Password, secrets.password.clone());
            set(ConnectTimeout, o.connect_timeout.to_string());
            set(Statement, o.statement_timeout.to_string());
            if let Some(path) = &o.ca {
                set(Ca, path.to_string_lossy().into_owned());
            }
            f.mode = match o.tls {
                _ if o.shared_memory => Mode::VerifyFull,
                Tls::Disable => Mode::Disable,
                Tls::Require => Mode::Require,
                Tls::VerifyFull => Mode::VerifyFull,
            };
        }
        match &profile.settings {
            Settings::Sqlite { file } => {
                f.driver = 1;
                set(File, file.to_string_lossy().into_owned());
            }
            Settings::Duckdb { file } => {
                f.driver = 10;
                set(File, file.to_string_lossy().into_owned());
            }
            Settings::Postgres {
                host,
                port,
                database,
                ssl_mode,
                ca,
                client,
                sni,
                hostaddr,
                application,
                connect_timeout,
                statement_timeout,
                keepalive,
                channel_binding,
            } => {
                set(Host, host.clone());
                set(Port, port.to_string());
                set(Database, database.clone());
                set(User, secrets.user.clone());
                set(Password, secrets.password.clone());
                set(KeyPassword, secrets.key_password.clone());
                set(Application, application.clone());
                set(ConnectTimeout, connect_timeout.to_string());
                set(Statement, statement_timeout.to_string());
                set(Keepalive, keepalive.to_string());
                if let Some(ip) = hostaddr {
                    set(Address, ip.to_string());
                }
                if let Some(path) = ca {
                    set(Ca, path.to_string_lossy().into_owned());
                }
                f.sni = *sni;
                f.mode = *ssl_mode;
                f.binding = match channel_binding {
                    Binding::Disable => ChannelBinding::Disable,
                    Binding::Prefer => ChannelBinding::Prefer,
                    Binding::Require => ChannelBinding::Require,
                };
                f.identity = match client {
                    Client::None => ClientCert::Off,
                    Client::Pem { cert, key } => {
                        set(Cert, cert.to_string_lossy().into_owned());
                        set(Key, key.to_string_lossy().into_owned());
                        ClientCert::Pem
                    }
                    Client::Pfx { file } => {
                        set(Pfx, file.to_string_lossy().into_owned());
                        ClientCert::Pfx
                    }
                };
            }
            _ => {}
        }
        if f.driver == Engine::Ms.id() {
            f.field(Database)
                .update(cx, |v, cx| v.set_placeholder(tr::ms_default_db(), w, cx));
        }
        f
    }
}

pub(super) enum Start {
    New,
    Saved,
}

pub(super) struct Manager {
    form: Form,
    busy: bool,
    light: bool,
    profiles: Vec<Profile>,
    editing: Option<uuid::Uuid>,
    remember: bool,
}

impl Manager {
    pub(super) fn new(start: Start, light: bool, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut form = Form::new(w, cx);
        let profiles = match start {
            Start::New => vec![],
            Start::Saved => profiles::list().unwrap_or_else(|e| {
                form.message = e.to_string();
                form.error = true;
                vec![]
            }),
        };
        if profiles.is_empty() {
            form.field(Name).update(cx, |input, cx| input.focus(w, cx));
        }
        Self {
            form,
            profiles,
            busy: false,
            light,
            editing: None,
            remember: true,
        }
    }
    pub(super) fn dismiss(&self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ManagerEvent::Close);
        }
    }
    pub(super) fn select_profile(
        &mut self,
        id: uuid::Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self.profiles.iter().position(|p| p.id == id) {
            self.select(i, w, cx);
        }
    }
    fn select(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.form.error = false;
        self.form.message = tr::reading_profile().into();
        let profile = self.profiles[i].clone();
        let read = cx.background_executor().spawn(async move {
            let secrets = profile.read_secrets();
            (profile, secrets)
        });
        cx.spawn_in(w, async move |this, cx| {
            let (profile, secrets) = read.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    s.busy = false;
                    s.editing = Some(profile.id);
                    s.remember = true;
                    let mut error = None;
                    s.form = Form::from_profile(
                        &profile,
                        secrets.unwrap_or_else(|e| {
                            error = Some(e.to_string());
                            Secrets::default()
                        }),
                        w,
                        cx,
                    );
                    if let Some(message) = error {
                        s.form.message = message;
                        s.form.error = true;
                    }
                    cx.notify()
                })
            });
        })
        .detach();
        cx.notify()
    }
    fn delete(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(profile) = self
            .profiles
            .iter()
            .find(|p| Some(p.id) == self.editing)
            .cloned()
        else {
            return;
        };
        let answer = w.prompt(
            PromptLevel::Warning,
            tr::delete_question(),
            Some(tr::delete_notice()),
            &[tr::delete(), tr::cancel()],
            cx,
        );
        self.busy = true;
        cx.spawn_in(w, async move |this, cx| {
            let id = profile.id;
            let result = if matches!(answer.await, Ok(0)) {
                Some(
                    cx.background_executor()
                        .spawn(async move { profile.delete() })
                        .await,
                )
            } else {
                None
            };
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    s.busy = false;
                    match result {
                        Some(Ok(())) => {
                            s.profiles.retain(|p| p.id != id);
                            s.editing = None;
                            s.form = Form::new(w, cx);
                        }
                        Some(Err(e)) => {
                            s.form.error = true;
                            s.form.message = e.to_string();
                        }
                        None => (),
                    }
                    cx.notify()
                })
            });
        })
        .detach();
        cx.notify()
    }
    fn pick(&mut self, key: Field, w: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr::choose_file().into()),
        });
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(files))) = picker.await
                && let Some(path) = files.first()
            {
                let _ = cx.update(|w, cx| {
                    this.update(cx, |s, cx| {
                        s.form.field(key).update(cx, |v, cx| {
                            v.set_value(path.to_string_lossy().to_string(), w, cx)
                        });
                        s.form.message.clear();
                        cx.notify()
                    })
                });
            }
        })
        .detach()
    }
    fn new_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let duck = self.form.driver == 10;
        if self.busy || !matches!(self.form.driver, 1 | 10) || self.editing.is_some() {
            return;
        }
        let dialog = cx.prompt_for_new_path(
            std::path::Path::new(""),
            Some(if duck {
                "database.duckdb"
            } else {
                "database.sqlite"
            }),
        );
        self.busy = true;
        self.form.message.clear();
        cx.spawn_in(w, async move |this, cx| {
            let result = match dialog.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move {
                            if duck {
                                dbhero_engine::duck::create(&path)?;
                            } else {
                                dbhero_engine::create::new_file(&path)?;
                            }
                            Ok(Some(path))
                        })
                        .await
                }
                Ok(Err(err)) => Err(err),
                _ => Ok(None),
            };
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    s.busy = false;
                    s.form.error = result.is_err();
                    match result {
                        Ok(Some(path)) => {
                            s.form
                                .field(File)
                                .update(cx, |v, cx| v.set_value(path.display().to_string(), w, cx));
                            s.form.message = if duck {
                                tr::duckdb_file_created()
                            } else {
                                tr::sqlite_file_created()
                            }
                            .into();
                        }
                        Ok(None) => {}
                        Err(err) => s.form.message = format!("{err:#}"),
                    }
                    cx.notify()
                })
            });
        })
        .detach();
        cx.notify();
    }

    fn connect(&mut self, apply: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let draft = match self.form.draft(cx) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("Ошибка заполнения формы подключения");
                self.form.message = e.to_string();
                self.form.error = true;
                cx.notify();
                return;
            }
        };
        tracing::info!(apply, driver = self.form.title(), "Проверка соединения");
        self.busy = true;
        self.form.error = false;
        self.form.message = tr::testing().into();
        let remember = self.remember;
        let editing = self.editing;
        let saved_id = draft.as_ref().filter(|_| remember).map(|(p, _)| p.id);
        let task = cx.background_executor().spawn(async move {
            let src = match &draft {
                Some((profile, secrets)) => profile.prepare(secrets)?,
                None => Source::demo(),
            };
            if !apply && src.remote() {
                let detail = match &src {
                    Source::Server(profile) => profile.check()?,
                    Source::Driver(profile) => profile.check()?,
                    _ => pg::check(&src)?,
                };
                return Ok::<_, anyhow::Error>((
                    src,
                    None,
                    tr::connected(detail),
                    history::History::default(),
                ));
            }
            let prepared = catalog::Prepared::open(&src, &dbhero_engine::Cancel::default())?;
            let text = if apply {
                if let Some((profile, secrets)) = draft {
                    if remember {
                        profile.save(secrets, editing)?;
                    }
                    profile.name
                } else {
                    src.label()
                }
            } else {
                tr::connected_objects(prepared.tables.len())
            };
            let history = if apply {
                history::History::load(&src)
            } else {
                history::History::default()
            };
            Ok((src, apply.then_some(prepared), text, history))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    s.busy = false;
                    match result {
                        Err(e) => {
                            tracing::warn!(error=%dbhero_engine::logging::kind(&e),"Ошибка подключения");
                            s.form.error = true;
                            s.form.message = format!("{e:#}")
                        }
                        Ok((_, None, message, _)) => s.form.message = message,
                        Ok((source, Some(tables), name, history)) => {
                            let view = cx
                                .new(|cx| Workspace::new(source, tables, history, s.light, w, cx));
                            cx.emit(ManagerEvent::Connected(name, view, saved_id));
                        }
                    }
                    cx.notify()
                })
            });
        })
        .detach();
        cx.notify()
    }
}

impl Manager {
    fn saved_picker(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let list = uniform_list(
            "saved-profiles",
            self.profiles.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let profile = &s.profiles[i];
                        p.button(("profile", i), "", "")
                            .debug_selector(move || format!("connection-profile-{i}"))
                            .h(px(42.))
                            .w_full()
                            .gap_3()
                            .child(logo(profile.driver(), 20.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(profile.name.clone()),
                            )
                            .child(
                                div()
                                    .text_color(p.muted)
                                    .child(driver_name(profile.driver())),
                            )
                            .child(glyph("right").text_color(p.muted))
                            .on_click(cx.listener(move |s, _, w, cx| s.select(i, w, cx)))
                    })
                    .collect::<Vec<_>>()
            }),
        );
        col()
            .size_full()
            .p_5()
            .gap_3()
            .bg(panel_tint(p.bg, cx))
            .rounded(DIALOG_INNER)
            .child(
                row()
                    .gap_3()
                    .child(bold(tr::saved_profiles()).text_lg())
                    .child(div().flex_1())
                    .when(self.busy, |r| {
                        r.child(div().text_color(p.muted).child(self.form.message.clone()))
                    })
                    .child(
                        p.button("create", "plus", tr::new_connection())
                            .debug_selector(|| "connection-create".into())
                            .on_click(cx.listener(|s, _, w, cx| {
                                if !s.busy {
                                    *s = Self::new(Start::New, s.light, w, cx);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        p.button("dismiss", "close", "")
                            .on_click(cx.listener(|s, _, _, cx| s.dismiss(cx))),
                    ),
            )
            .child(list.flex_1().min_h_0().w_full())
    }
}

impl Render for Manager {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.light);
        let frame = col()
            .size_full()
            .font_family(gpui_component::Theme::global(cx).font_family.clone())
            .text_size(px(13.))
            .text_color(p.text);
        if self.editing.is_none() && !self.profiles.is_empty() {
            return frame.child(self.saved_picker(p, cx));
        }
        let f = &self.form;
        let mut side = col()
            .w(px(224.))
            .h_full()
            .bg(panel_tint(p.panel, cx))
            .rounded_tl(DIALOG_INNER)
            .rounded_bl(DIALOG_INNER)
            .border_r_1()
            .border_color(p.line)
            .p_3()
            .gap_1()
            .id("drivers")
            .overflow_y_scroll();
        side = side.child(bold(tr::new_connection()).p_2());
        let order = [0, 1, 10, 2, 3, 6, 4]
            .into_iter()
            .chain(dbhero_engine::drivers::ordered().map(|d| d.id));
        for i in order {
            let name = driver_name(i);
            let item = row()
                .h(px(40.))
                .flex_none()
                .rounded(px(4.))
                .px_3()
                .child(logo(i, 24.))
                .child(name);
            side =
                if i < 3 || i == 10 || Engine::from_id(i).is_some() || Driver::from_id(i).is_some()
                {
                    side.child(
                        item.id(("driver", i))
                            .debug_selector(move || format!("driver-{i}"))
                            .cursor_pointer()
                            .hover(move |d| d.bg(p.hover))
                            .when(
                                f.driver == i && f.preset.is_none() && self.editing.is_none(),
                                |d| d.bg(p.selected),
                            )
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if !s.busy {
                                    tracing::debug!(driver = driver_name(i), "Выбор драйвера");
                                    if s.editing.is_some()
                                        || s.form.driver != i
                                        || s.form.preset.is_some()
                                    {
                                        s.form = Form::new(w, cx);
                                        if let Some(driver) = Driver::from_id(i) {
                                            s.form.mode = Mode::VerifyFull;
                                            for (field, value) in [
                                                (Port, driver.port(true).to_string()),
                                                (Database, driver.database().into()),
                                                (User, driver.default_user().into()),
                                            ] {
                                                s.form
                                                    .field(field)
                                                    .update(cx, |v, cx| v.set_value(value, w, cx));
                                            }
                                        }
                                        if let Some(engine) = Engine::from_id(i) {
                                            s.form.field(Port).update(cx, |v, cx| {
                                                v.set_value(engine.port().to_string(), w, cx)
                                            });
                                            s.form.field(Database).update(cx, |v, cx| {
                                                v.set_value("", w, cx);
                                                if engine == Engine::Ms {
                                                    v.set_placeholder(tr::ms_default_db(), w, cx);
                                                }
                                            });
                                        }
                                        // Switching drivers starts a new profile, never an edit.
                                        s.profiles.clear();
                                        s.editing = None;
                                        s.remember = true;
                                    }
                                    s.form.driver = i;
                                    s.form.message.clear();
                                    cx.notify()
                                }
                            })),
                    )
                } else {
                    side.child(item.text_color(p.muted))
                }
        }
        side = side.child(
            div()
                .flex_none()
                .px_3()
                .pt_2()
                .text_color(p.muted)
                .child(tr::compatible()),
        );
        for (idx, preset) in dbhero_engine::drivers::PRESETS.iter().enumerate() {
            side = side.child(
                row()
                    .h(px(40.))
                    .flex_none()
                    .rounded(px(4.))
                    .px_3()
                    .child(preset_logo(preset.slug, 24.))
                    .child(preset.name)
                    .id(("preset", idx))
                    .debug_selector(move || format!("preset-{}", preset.slug))
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.hover))
                    .when(f.preset == Some(idx) && self.editing.is_none(), |d| {
                        d.bg(p.selected)
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !s.busy {
                            tracing::debug!(driver = preset.name, "Выбор драйвера");
                            if s.editing.is_some()
                                || s.form.preset != Some(idx)
                                || s.form.driver != preset.driver
                            {
                                s.form = Form::new(w, cx);
                                s.form.driver = preset.driver;
                                s.form.preset = Some(idx);
                                if Driver::from_id(preset.driver).is_some() {
                                    s.form.mode = Mode::VerifyFull;
                                }
                                for (field, value) in [
                                    (Name, preset.name.to_owned()),
                                    (Port, preset.port.to_string()),
                                    (Database, preset.database.to_owned()),
                                    (User, preset.user.to_owned()),
                                ] {
                                    s.form
                                        .field(field)
                                        .update(cx, |v, cx| v.set_value(value, w, cx));
                                }
                                // Switching presets starts a new profile, never an edit.
                                s.profiles.clear();
                                s.editing = None;
                                s.remember = true;
                            }
                            s.form.message.clear();
                            cx.notify()
                        }
                    })),
            );
        }
        let mut body = col()
            .flex_1()
            .h_full()
            .bg(panel_tint(p.bg, cx))
            .rounded_tr(DIALOG_INNER)
            .rounded_br(DIALOG_INNER)
            .p_6()
            .gap_3()
            .child(
                row()
                    .gap_3()
                    .mb_0()
                    .child(f.preset.map_or_else(
                        || logo(f.driver, 36.),
                        |i| preset_logo(dbhero_engine::drivers::PRESETS[i].slug, 36.),
                    ))
                    .child(bold(f.title()).text_lg())
                    .child(div().flex_1())
                    .when(self.editing.is_some(), |d| {
                        d.child(
                            p.button("delete-profile", "", tr::delete_profile())
                                .text_color(p.bad)
                                .on_click(cx.listener(|s, _, w, cx| s.delete(w, cx))),
                        )
                    })
                    .child(
                        p.button("dismiss", "close", "")
                            .on_click(cx.listener(|s, _, _, cx| s.dismiss(cx))),
                    ),
            );
        let field = |key: Field, label: &'static str| {
            row()
                .flex_none()
                .child(div().w(px(150.)).child(label))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(f.field(key)).disabled(self.busy)),
                )
                .when(matches!(key, File | Ca | Cert | Key | Pfx), |d| {
                    d.child(
                        p.button(("browse", key as usize), "folder", tr::browse())
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if !s.busy {
                                    s.pick(key, w, cx)
                                }
                            })),
                    )
                })
        };
        let tip = |text: &'static str| div().text_xs().text_color(p.muted).child(text);
        let mut panel = col().gap_3();
        if f.driver >= 2 {
            let mut tabs = row().gap_1().flex_none().border_b_1().border_color(p.line);
            for (tab, name, icon) in [
                (Tab::General, tr::general(), "db"),
                (Tab::Tls, "SSL / TLS", "shield"),
                (Tab::Advanced, tr::advanced(), "settings"),
            ] {
                if f.shared_memory && tab == Tab::Tls {
                    continue;
                }
                tabs = tabs.child(
                    p.button(name, icon, name)
                        .debug_selector(move || format!("connection-tab-{}", tab as usize))
                        .h(px(36.))
                        .rounded_none()
                        .when(tab == f.tab, |d| {
                            d.border_b_2().border_color(p.blue).text_color(p.blue)
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.form.tab = tab;
                            cx.notify()
                        })),
                )
            }
            body = body.child(
                tabs.child(div().flex_1()).child(
                    div()
                        .font_family(dbhero_ui::code_font())
                        .text_color(p.muted)
                        .child(if f.shared_memory {
                            "LPC"
                        } else {
                            f.mode.name()
                        }),
                ),
            );
        }
        match f.driver {
            0 => {
                panel = panel
                    .child(tr::demo_sqlite())
                    .child(tip(tr::demo_description()))
            }
            driver @ (1 | 10) => {
                let duck = driver == 10;
                panel = panel
                    .child(field(Name, tr::name()))
                    .child(field(File, tr::file()))
                    .when(self.editing.is_none(), |panel| {
                        panel.child(
                            row().pl(px(154.)).child(
                                p.button(
                                    "file-new",
                                    "plus",
                                    if duck {
                                        tr::duckdb_new_file()
                                    } else {
                                        tr::sqlite_new_file()
                                    },
                                )
                                .text_color(p.blue)
                                .when(self.busy, |button| button.opacity(0.5))
                                .on_click(cx.listener(|s, _, w, cx| s.new_file(w, cx))),
                            ),
                        )
                    })
                    .child(tip(if duck {
                        tr::duckdb_file_hint()
                    } else {
                        tr::sqlite_file_hint()
                    }))
            }
            _ => match f.tab {
                Tab::General => {
                    panel = panel.child(field(Name, tr::name()));
                    let mssql = f.driver == Engine::Ms.id();
                    if mssql && (cfg!(windows) || f.windows_auth || f.shared_memory) {
                        let mut protocols =
                            row().child(div().w(px(150.)).child(tr::ms_transport()));
                        for (local, label) in [(false, "TCP/IP"), (true, tr::ms_local())] {
                            protocols = protocols.child(
                                p.button(("ms-protocol", local as usize), "", label)
                                    .when(f.shared_memory == local, |d| {
                                        d.bg(p.selected).text_color(p.blue)
                                    })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if !s.busy && (!local || cfg!(windows)) {
                                            s.form.shared_memory = local;
                                            s.form.message.clear();
                                            cx.notify();
                                        }
                                    })),
                            );
                        }
                        panel = panel.child(protocols);
                    }
                    panel = panel.child(field(
                        Host,
                        if f.shared_memory {
                            tr::ms_instance()
                        } else {
                            tr::host()
                        },
                    ));
                    if f.shared_memory {
                        panel = panel.child(tip(tr::ms_local_hint()));
                    } else {
                        panel = panel.child(field(Port, tr::port()));
                    }
                    let network = Driver::from_id(f.driver);
                    panel = panel.child(field(
                        Database,
                        network.map_or_else(tr::database, |d| (d.info().database_label)()),
                    ));
                    if network.is_some_and(|d| d.info().has_auth_source) {
                        panel = panel.child(field(AuthSource, tr::mongo_auth_source()));
                    }
                    if mssql && (cfg!(windows) || f.windows_auth) {
                        let mut methods = row().child(div().w(px(150.)).child(tr::ms_auth()));
                        for (windows, label) in [(false, "SQL Server"), (true, "Windows")] {
                            methods = methods.child(
                                p.button(("ms-auth", windows as usize), "", label)
                                    .when(f.windows_auth == windows, |d| {
                                        d.bg(p.selected).text_color(p.blue)
                                    })
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        if !s.busy && (!windows || cfg!(windows)) {
                                            s.form.windows_auth = windows;
                                            if windows {
                                                for field in [User, Password] {
                                                    s.form
                                                        .field(field)
                                                        .update(cx, |v, cx| v.set_value("", w, cx));
                                                }
                                            }
                                            s.form.message.clear();
                                            cx.notify();
                                        }
                                    })),
                            );
                        }
                        panel = panel.child(methods);
                    }
                    if f.windows_auth {
                        panel = panel.child(tip(tr::ms_integrated_hint()));
                    } else {
                        panel = panel
                            .child(field(User, tr::username()))
                            .child(field(Password, tr::password()))
                            .child(tip(
                                if let Some(preset) =
                                    f.preset.map(|i| &dbhero_engine::drivers::PRESETS[i])
                                {
                                    (preset.hint)()
                                } else if f.driver == 2 {
                                    tr::credentials_hint()
                                } else if let Some(driver) = Driver::from_id(f.driver) {
                                    (driver.info().hint)()
                                } else {
                                    tr::server_access_hint()
                                },
                            ));
                    }
                }
                Tab::Tls => {
                    let mut modes = row().gap_1().flex_none();
                    for mode in Mode::ALL {
                        if f.driver != 2
                            && !matches!(mode, Mode::Disable | Mode::Require | Mode::VerifyFull)
                        {
                            continue;
                        }
                        modes = modes.child(
                            p.button(mode.name(), "", mode.name())
                                .debug_selector(move || format!("connection-tls-{}", mode.name()))
                                .px_2()
                                .when(f.mode == mode, |d| d.bg(p.selected).text_color(p.blue))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if !s.busy {
                                        if let Some(driver) = Driver::from_id(s.form.driver) {
                                            let old = driver.port(s.form.mode != Mode::Disable);
                                            let new = driver.port(mode != Mode::Disable);
                                            let port = s.form.field(Port);
                                            if new != old
                                                && port.read(cx).value().as_str() == old.to_string()
                                            {
                                                port.update(cx, |v, cx| {
                                                    v.set_value(new.to_string(), w, cx)
                                                });
                                            }
                                        }
                                        s.form.mode = mode;
                                        s.form.message.clear();
                                        cx.notify()
                                    }
                                })),
                        )
                    }
                    let note = match f.mode {
                        Mode::Disable => tr::tls_disable(),
                        Mode::Allow => tr::tls_allow(),
                        Mode::Prefer => tr::tls_prefer(),
                        Mode::Require if f.driver != 2 => tr::tls_no_verify(),
                        Mode::Require => tr::tls_require(),
                        Mode::VerifyCa => tr::tls_verify_ca(),
                        Mode::VerifyFull => tr::tls_verify_full(),
                    };
                    panel = panel
                        .child(modes)
                        .child(tip(note).when(f.mode != Mode::VerifyFull, |d| d.text_color(p.bad)));
                    if f.driver != 2 && f.mode == Mode::VerifyFull {
                        panel = panel.child(field(Ca, tr::root_pem()));
                    }
                    if f.driver == 2 && f.mode != Mode::Disable {
                        panel = panel
                            .child(field(Ca, tr::root_pem()))
                            .child(tip(tr::ca_hint()));
                        let mut choices = row().child(div().w(px(150.)).child(tr::client_cert()));
                        for (kind, label) in [
                            (ClientCert::Off, tr::none()),
                            (ClientCert::Pem, tr::pem_pair()),
                            (ClientCert::Pfx, "PKCS#12"),
                        ] {
                            choices = choices.child(
                                p.button(label, "", label)
                                    .when(f.identity == kind, |d| {
                                        d.bg(p.selected).text_color(p.blue)
                                    })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if !s.busy {
                                            s.form.identity = kind;
                                            s.form.message.clear();
                                            cx.notify()
                                        }
                                    })),
                            )
                        }
                        panel = panel.child(choices);
                        match f.identity {
                            ClientCert::Off => {}
                            ClientCert::Pem => {
                                panel = panel
                                    .child(field(Cert, tr::cert_pem()))
                                    .child(field(Key, tr::private_key()))
                                    .child(field(KeyPassword, tr::key_password()))
                            }
                            ClientCert::Pfx => {
                                panel = panel
                                    .child(field(Pfx, tr::container_file()))
                                    .child(field(KeyPassword, tr::container_password()))
                            }
                        }
                    }
                }
                Tab::Advanced if f.driver != 2 => {
                    panel = panel
                        .child(field(ConnectTimeout, tr::connect_seconds()))
                        .child(field(Statement, tr::query_ms()))
                        .child(tip(tr::statement_timeout_hint()));
                }
                Tab::Advanced => {
                    panel = panel
                        .child(field(Address, tr::connect_ip()))
                        .child(tip(tr::ssh_hint()))
                        .child(field(Application, tr::app_name()))
                        .child(field(ConnectTimeout, tr::connect_seconds()))
                        .child(field(Statement, tr::query_ms()))
                        .child(field(Keepalive, tr::keepalive()))
                        .child(tip(tr::zero_disables()));
                    let mut binding = row().child(div().w(px(150.)).child("Channel binding"));
                    for (mode, label) in [
                        (ChannelBinding::Disable, "disable"),
                        (ChannelBinding::Prefer, "prefer"),
                        (ChannelBinding::Require, "require"),
                    ] {
                        binding = binding.child(
                            p.button(SharedString::from(format!("binding-{label}")), "", label)
                                .when(mode == f.binding, |d| d.bg(p.selected).text_color(p.blue))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if !s.busy {
                                        s.form.binding = mode;
                                        s.form.message.clear();
                                        cx.notify()
                                    }
                                })),
                        )
                    }
                    panel = panel.child(binding).child(
                        p.button(
                            "sni",
                            if f.sni { "check" } else { "shield" },
                            if f.sni {
                                tr::send_sni()
                            } else {
                                tr::sni_disabled()
                            },
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            if !s.busy {
                                s.form.sni = !s.form.sni;
                                s.form.message.clear();
                                cx.notify()
                            }
                        })),
                    );
                }
            },
        }
        body = body.child(
            col()
                .id(("form", f.tab as usize))
                .flex_1()
                .overflow_y_scroll()
                .child(panel.flex_none()),
        );
        body = body
            .child(
                div()
                    .flex_none()
                    .h(px(40.))
                    .min_h_0()
                    .id("status")
                    .overflow_y_scroll()
                    .text_color(if f.error { p.bad } else { p.good })
                    .child(f.message.clone()),
            )
            .child(
                row()
                    .border_t_1()
                    .border_color(p.line)
                    .pt_4()
                    .child(
                        p.button("test", "run", tr::test())
                            .on_click(cx.listener(|s, _, w, cx| s.connect(false, w, cx))),
                    )
                    .when(f.driver != 0, |d| {
                        d.child(
                            p.button(
                                "remember",
                                if self.remember { "check" } else { "time" },
                                if self.remember {
                                    tr::save_profile()
                                } else {
                                    tr::session_only()
                                },
                            )
                            .when(self.remember, |d| d.text_color(p.blue))
                            .on_click(cx.listener(|s, _, _, cx| {
                                if !s.busy {
                                    s.remember = !s.remember;
                                    cx.notify()
                                }
                            })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        p.button("cancel", "", tr::cancel())
                            .on_click(cx.listener(|s, _, _, cx| s.dismiss(cx))),
                    )
                    .child(
                        p.primary_button("connect", tr::connect())
                            .on_click(cx.listener(|s, _, w, cx| s.connect(true, w, cx))),
                    ),
            );
        frame.child(div().flex().flex_1().min_h_0().child(side).child(body))
    }
}
