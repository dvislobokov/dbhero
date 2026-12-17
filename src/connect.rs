use super::*;
use anyhow::Context as _;
use db::pg::{self, Mode};
use gpui_component::input::InputEvent;
use postgres::config::ChannelBinding;
use profiles::{Binding, Client, Profile, Secrets, Settings};
use shell::ManagerEvent;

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
    fields: Vec<Entity<InputState>>,
    tab: Tab,
    mode: Mode,
    identity: ClientCert,
    sni: bool,
    binding: ChannelBinding,
    pub message: String,
    error: bool,
}
const NAMES: [&str; 8] = [
    "Демобаза",
    "SQLite",
    "PostgreSQL",
    "MySQL",
    "SQL Server",
    "MongoDB",
    "MariaDB",
    "Redis",
];

impl Form {
    fn new(w: &mut Window, cx: &mut Context<Manager>) -> Self {
        let defaults = pg::Options::default();
        let mut fields = Vec::new();
        for (key, placeholder, value) in [
            (File, "Путь к файлу", String::new()),
            (Host, "Имя сервера", defaults.host),
            (Port, "Порт", defaults.port.to_string()),
            (Database, "База данных", defaults.db),
            (User, "Пользователь", String::new()),
            (Password, "Пароль", String::new()),
            (Ca, "Системные центры сертификации", String::new()),
            (Cert, "Сертификат и цепочка PEM", String::new()),
            (Key, "Закрытый ключ PEM", String::new()),
            (Pfx, "Контейнер .p12 или .pfx", String::new()),
            (KeyPassword, "Если задан", String::new()),
            (Address, "Автоматически по имени хоста", String::new()),
            (Application, "Имя приложения", defaults.app_name),
            (
                ConnectTimeout,
                "В секундах",
                defaults.connect_timeout.to_string(),
            ),
            (
                Statement,
                "В миллисекундах",
                defaults.statement_timeout.to_string(),
            ),
            (Keepalive, "В секундах", defaults.keepalive.to_string()),
            (Name, "Автоматически по имени базы", String::new()),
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
            tab: Tab::General,
            mode: defaults.mode,
            identity: ClientCert::Off,
            sni: defaults.sni,
            binding: defaults.binding,
            message: String::new(),
            error: false,
        }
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
            1 => {
                let file = std::path::PathBuf::from(text(File));
                anyhow::ensure!(!file.as_os_str().is_empty(), "Выберите файл SQLite");
                if name.is_empty() {
                    name = file
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                }
                Settings::Sqlite { file }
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
                    port: text(Port).parse().context("Проверьте порт")?,
                    database: text(Database),
                    ssl_mode: self.mode,
                    client,
                    sni: self.sni,
                    ca: (!ca.is_empty() && self.mode != Mode::Disable).then(|| ca.into()),
                    hostaddr: if addr.is_empty() {
                        None
                    } else {
                        Some(addr.parse().context("Неверный IP-адрес")?)
                    },
                    application: text(Application),
                    connect_timeout: text(ConnectTimeout)
                        .parse()
                        .context("Проверьте тайм-аут подключения")?,
                    statement_timeout: text(Statement)
                        .parse()
                        .context("Проверьте тайм-аут запроса")?,
                    keepalive: text(Keepalive)
                        .parse()
                        .context("Проверьте интервал keepalive")?,
                    channel_binding: match self.binding {
                        ChannelBinding::Disable => Binding::Disable,
                        ChannelBinding::Require => Binding::Require,
                        _ => Binding::Prefer,
                    },
                }
            }
            _ => anyhow::bail!("Драйвер недоступен"),
        };
        Ok(Some((Profile::new(name, settings), secrets)))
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
        match &profile.settings {
            Settings::Sqlite { file } => {
                f.driver = 1;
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
        }
        f
    }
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
    pub(super) fn new(light: bool, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut form = Form::new(w, cx);
        let profiles = profiles::list().unwrap_or_else(|e| {
            form.message = e.to_string();
            form.error = true;
            vec![]
        });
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
    fn select(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.form.error = false;
        self.form.message = "Чтение профиля…".into();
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
            "Удалить сохранённое подключение?",
            Some("Профиль и данные входа будут удалены. Открытые вкладки останутся."),
            &["Удалить", "Отмена"],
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
            prompt: Some("Выбрать файл".into()),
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
        tracing::info!(
            apply,
            driver = NAMES[self.form.driver],
            "Проверка соединения"
        );
        self.busy = true;
        self.form.error = false;
        self.form.message = "Проверка соединения…".into();
        let remember = self.remember;
        let editing = self.editing;
        let task = cx.background_executor().spawn(async move {
            let src = match &draft {
                Some((profile, secrets)) => profile.prepare(secrets)?,
                None => Source::Demo,
            };
            if !apply && src.pg() {
                let detail = pg::check(&src)?;
                return Ok::<_, anyhow::Error>((
                    src,
                    db::Catalog::default(),
                    format!("Подключено · {detail}"),
                    history::History::default(),
                ));
            }
            let tables = src.catalog()?;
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
                format!("Соединение установлено · объектов {}", tables.tables.len())
            };
            let history = if apply {
                history::History::load(&src)
            } else {
                history::History::default()
            };
            Ok((src, tables, text, history))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |s, cx| {
                    s.busy = false;
                    match result {
                        Err(e) => {
                            tracing::warn!(error=%crate::logging::kind(&e),"Ошибка подключения");
                            s.form.error = true;
                            s.form.message = format!("{e:#}")
                        }
                        Ok((_, _, message, _)) if !apply => s.form.message = message,
                        Ok((source, tables, name, history)) => {
                            let view = cx
                                .new(|cx| Workspace::new(source, tables, history, s.light, w, cx));
                            cx.emit(ManagerEvent::Connected(name, view));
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

impl Render for Manager {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.light);
        let f = &self.form;
        let mut side = col()
            .w(px(224.))
            .h_full()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.line)
            .p_3()
            .gap_1()
            .id("profiles")
            .overflow_y_scroll();
        if !self.profiles.is_empty() {
            side = side.child(bold("Сохранённые").p_2());
            for (i, profile) in self.profiles.iter().enumerate() {
                side = side.child(
                    p.button(("profile", i), "", "")
                        .h(px(36.))
                        .child(logo(if profile.postgres() { 2 } else { 1 }, 20.))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(profile.name.clone()),
                        )
                        .when(self.editing == Some(profile.id), |d| d.bg(p.selected))
                        .on_click(cx.listener(move |s, _, w, cx| s.select(i, w, cx))),
                );
            }
        }
        side = side.child(bold("Новое подключение").p_2());
        for (i, name) in NAMES.iter().enumerate() {
            if i == 3 {
                side = side.child(
                    div()
                        .px_2()
                        .mt_3()
                        .mb_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child("Драйверы в планах"),
                )
            }
            let item = row()
                .h(px(40.))
                .flex_none()
                .rounded(px(4.))
                .px_3()
                .child(logo(i, 24.))
                .child(*name);
            side = if i < 3 {
                side.child(
                    item.id(("driver", i))
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.hover))
                        .when(f.driver == i && self.editing.is_none(), |d| {
                            d.bg(p.selected)
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if !s.busy {
                                tracing::debug!(driver = NAMES[i], "Выбор драйвера");
                                if s.editing.is_some() || s.form.driver != i {
                                    s.form = Form::new(w, cx);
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
        let mut body = col().flex_1().h_full().p_6().gap_3().child(
            row()
                .gap_3()
                .mb_0()
                .child(logo(f.driver, 36.))
                .child(bold(NAMES[f.driver]).text_lg())
                .child(div().flex_1())
                .when(self.editing.is_some(), |d| {
                    d.child(
                        p.button("delete-profile", "", "Удалить профиль")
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
                        p.button(("browse", key as usize), "folder", "Обзор")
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
        if f.driver == 2 {
            let mut tabs = row().gap_1().flex_none().border_b_1().border_color(p.line);
            for (tab, name, icon) in [
                (Tab::General, "Основные", "db"),
                (Tab::Tls, "SSL / TLS", "shield"),
                (Tab::Advanced, "Дополнительно", "settings"),
            ] {
                tabs = tabs.child(
                    p.button(name, icon, name)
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
                        .font_family("Consolas")
                        .text_color(p.muted)
                        .child(f.mode.name()),
                ),
            );
        }
        match f.driver {
            0 => panel = panel.child("SQLite в памяти · shop_demo").child(tip(
                "Таблицы клиентов и заказов, индексы, связи, представление и триггер. Данные доступны только для чтения.",
            )),
            1 => {
                panel = panel
                    .child(field(Name,"Название"))
                    .child(field(File, "Файл"))
                    .child(tip("Файл открывается только для чтения."))
            }
            _ => {
                match f.tab {
                    Tab::General => panel = panel
                        .child(field(Name,"Название"))
                        .child(field(Host, "Хост"))
                        .child(field(Port, "Порт"))
                        .child(field(Database, "База данных"))
                        .child(field(User, "Пользователь"))
                        .child(field(Password, "Пароль"))
                        .child(tip(
                            "Логин и пароли сохраняются только в системном хранилище. Для входа по сертификату пароль базы можно не указывать.",
                        )),
                    Tab::Tls => {
                        let mut modes = row().gap_1().flex_none();
                        for mode in Mode::ALL {
                            modes = modes.child(
                                p.button(mode.name(), "", mode.name())
                                    .px_2()
                                    .when(f.mode == mode, |d| d.bg(p.selected).text_color(p.blue))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if !s.busy {
                                            s.form.mode = mode;
                                            s.form.message.clear();
                                            cx.notify()
                                        }
                                    })),
                            )
                        }
                        let note = match f.mode {
                            Mode::Disable => "Соединение без TLS. Используйте только в доверенной сети или через туннель.",
                            Mode::Allow => "Сначала без TLS. При отказе сервера возможна повторная попытка с TLS.",
                            Mode::Prefer => "Сначала TLS. Если сервер не поддерживает TLS, соединение будет открытым.",
                            Mode::Require => "Требуется TLS. Без файла CA сертификат сервера не проверяется.",
                            Mode::VerifyCa => "Проверяется цепочка доверия сервера. Имя хоста не проверяется.",
                            Mode::VerifyFull => "Проверяются цепочка доверия и имя сервера из поля «Хост».",
                        };
                        panel = panel
                            .child(modes)
                            .child(tip(note).when(f.mode != Mode::VerifyFull, |d| d.text_color(p.bad)));
                        if f.mode != Mode::Disable {
                            panel = panel
                                .child(field(Ca, "Корневой CA · PEM"))
                                .child(tip(
                                    "Файл CA заменяет системные корни. В allow, prefer и require при TLS он включает проверку цепочки.",
                                ));
                            let mut choices = row().child(div().w(px(150.)).child("Сертификат клиента"));
                            for (kind, label) in [
                                (ClientCert::Off, "Нет"),
                                (ClientCert::Pem, "PEM + ключ"),
                                (ClientCert::Pfx, "PKCS#12"),
                            ] {
                                choices = choices.child(
                                    p.button(label, "", label)
                                        .when(f.identity == kind, |d| d.bg(p.selected).text_color(p.blue))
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
                                        .child(field(Cert, "Сертификат · PEM"))
                                        .child(field(Key, "Закрытый ключ"))
                                        .child(field(KeyPassword, "Пароль ключа"))
                                }
                                ClientCert::Pfx => {
                                    panel = panel
                                        .child(field(Pfx, "Файл P12 / PFX"))
                                        .child(field(KeyPassword, "Пароль контейнера"))
                                }
                            }
                        }
                    }
                    Tab::Advanced => {
                        panel = panel
                            .child(field(Address, "IP для соединения"))
                            .child(tip(
                                "Для SSH-туннеля укажите здесь 127.0.0.1, а в поле «Хост» — имя из сертификата.",
                            ))
                            .child(field(Application, "Имя приложения"))
                            .child(field(ConnectTimeout, "Подключение, с"))
                            .child(field(Statement, "Запрос, мс"))
                            .child(field(Keepalive, "TCP keepalive, с"))
                            .child(tip("Ноль отключает ограничение времени запроса или TCP keepalive."));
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
                                    "Передавать имя сервера (SNI)"
                                } else {
                                    "Имя сервера (SNI) отключено"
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
                }
            }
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
                        p.button("test", "run", "Проверить")
                            .on_click(cx.listener(|s, _, w, cx| s.connect(false, w, cx))),
                    )
                    .when(f.driver != 0, |d| {
                        d.child(
                            p.button(
                                "remember",
                                if self.remember { "check" } else { "time" },
                                if self.remember {
                                    "Сохранить профиль"
                                } else {
                                    "Только сеанс"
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
                        p.button("cancel", "", "Отмена")
                            .on_click(cx.listener(|s, _, _, cx| s.dismiss(cx))),
                    )
                    .child(
                        p.primary_button("connect", "Подключиться")
                            .on_click(cx.listener(|s, _, w, cx| s.connect(true, w, cx))),
                    ),
            );
        col()
            .size_full()
            .font_family("Segoe UI")
            .text_size(px(13.))
            .bg(p.bg)
            .text_color(p.text)
            .child(div().flex().flex_1().min_h_0().child(side).child(body))
    }
}
