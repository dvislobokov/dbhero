use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Ru,
    En,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::Ru, Self::En];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ru => "Русский",
            Self::En => "English",
        }
    }

    pub fn activate(self) {
        gpui_component::set_locale(match self {
            Self::Ru => "ru",
            Self::En => "en",
        });
    }

    fn current() -> Self {
        match &*gpui_component::locale() {
            "ru" => Self::Ru,
            _ => Self::En,
        }
    }
}

// One row per message. Rust checks the arguments in every translation,
// including when a translator changes their order.
macro_rules! messages {
    ($($key:ident $(($($arg:ident),+))? => $en:literal, $ru:literal;)*) => {
        $(messages!(@define $key $(($($arg),+))? => $en, $ru);)*
    };
    (@define $key:ident => $en:literal, $ru:literal) => {
        pub fn $key() -> &'static str {
            match Language::current() {
                Language::En => $en,
                Language::Ru => $ru,
            }
        }
    };
    (@define $key:ident ($($arg:ident),+) => $en:literal, $ru:literal) => {
        pub fn $key($($arg: impl std::fmt::Display),+) -> String {
            match Language::current() {
                Language::En => format!($en, $($arg=$arg),+),
                Language::Ru => format!($ru, $($arg=$arg),+),
            }
        }
    };
}

messages! {
    settings => "Settings", "Настройки";
    appearance => "Appearance", "Внешний вид";
    editor => "Editor", "Редактор";
    language => "Interface language", "Язык интерфейса";
    theme => "Theme", "Тема";
    dark => "Dark", "Тёмная";
    light => "Light", "Светлая";
    font_size => "SQL font size", "Размер шрифта SQL";
    settings_error => "Could not save settings", "Не удалось сохранить настройки";
    settings_read_error => "Could not load settings.json. Saving will replace it.", "Не удалось прочитать settings.json. Сохранение заменит файл.";
    builtin => "built-in", "встроенная";
    extension_hint => "extension", "расширение";
    virtual_table => "Virtual table", "Виртуальная таблица";
    string_comparison => "String comparison", "Сравнение строк";
    null_value => "No value", "Нет значения";
    integer => "Integer", "Целое";
    real => "Real", "Вещественное";
    text => "Text", "Текст";
    bytes => "Bytes", "Байты";
    step => "step", "шаг";

    editor_only => "Editor only", "Без выполнения";
    running => "Running…", "Выполняется…";
    run => "Run", "Выполнить";
    completion_hint => "Suggestions · Ctrl+Space", "Подсказки · Ctrl+Space";
    history => "History", "История";
    open => "Open", "Открыть";
    save => "Save", "Сохранить";
    empty_history => "Queries you run will appear here", "Здесь появятся выполненные запросы";
    executing => "Executing…", "Выполнение…";
    demo => "Demo database", "Демобаза";
    read_only => "Read only", "Только чтение";
    autosave_off => "Tab autosave unavailable", "Автосохранение вкладок недоступно";
    connections => "Connections", "Подключения";

    data => "Data", "Данные";
    structure => "Structure", "Структура";
    loading => "Loading…", "Загрузка…";
    refresh => "Refresh", "Обновить";
    load_data => "Load data", "Загрузить данные";

    exit_question => "Quit DB Hero?", "Закрыть DB Hero?";
    unsaved_tabs => "Some tabs could not be saved. Return to the editor to save your SQL to a file.", "Не все вкладки удалось сохранить. Вернитесь к редактору, чтобы сохранить SQL в файл.";
    busy_exit => "Query text is saved. Results of running queries will be lost.", "Текст запросов сохранён, но результаты выполняющихся запросов будут потеряны.";
    back => "Go back", "Вернуться";
    quit_anyway => "Quit anyway", "Всё равно закрыть";
    disconnect_unsaved => "Could not save tabs. Disconnecting may discard SQL.", "Не удалось сохранить вкладки. Закрытие может привести к потере SQL.";
    disconnect_notice => "Tabs and SQL will reopen the next time you connect. Query results will be discarded.", "Вкладки и SQL восстановятся при следующем подключении. Результаты запросов будут закрыты.";
    disconnect_question(name) => "Disconnect from “{name}”?", "Отключиться от «{name}»?";
    cancel => "Cancel", "Отмена";
    close => "Close", "Закрыть";
    search_objects => "Search objects", "Поиск объектов";
    objects => "Objects", "Объекты";
    connection => "Connection", "Подключение";
    collapse_all => "Collapse all connections", "Свернуть все подключения";
    refreshing => "Refreshing…", "Обновление…";
    retry_error(e) => "Retry · {e}", "Повторить · {e}";
    loading_structure => "Loading structure…", "Загрузка структуры…";
    no_objects => "No objects", "Нет объектов";
    retry => "Retry", "Повторить";

    switch_connection => "Switch to connection", "Перейти к подключению";
    new_console => "New SQL console", "Новая SQL-консоль";
    refresh_objects => "Refresh objects", "Обновить объекты";
    copy_database => "Copy database name", "Копировать имя базы";
    schema_sql => "List schema objects in SQL", "Объекты схемы в SQL";
    connection_console => "New console for connection", "Новая SQL-консоль подключения";
    refresh_catalog => "Refresh catalog", "Обновить каталог";
    copy_schema => "Copy schema name", "Копировать имя схемы";
    copy_identifier => "Copy SQL identifier", "Копировать SQL-идентификатор";
    copy_description => "Copy description", "Копировать описание";
    open_data => "Open data", "Открыть данные";
    open_structure => "Open structure", "Открыть структуру";
    open_ddl => "Open DDL", "Открыть DDL";
    copy_ddl => "Copy DDL", "Копировать DDL";
    select_console => "SELECT in new console", "SELECT в новой консоли";
    refresh_structure => "Refresh structure", "Обновить структуру";
    copy_name => "Copy name", "Копировать имя";
    copy_qualified => "Copy qualified name", "Копировать полное имя";
    copy_select => "Copy SELECT", "Копировать SELECT";
    refresh_list => "Refresh list", "Обновить список";
    copy_signature => "Copy name or signature", "Копировать имя или сигнатуру";
    retry_loading => "Retry loading", "Повторить загрузку";
    copy_error => "Copy error", "Копировать ошибку";
    collapse => "Collapse", "Свернуть";
    expand => "Expand", "Развернуть";
    manage_connections => "Connections…", "Подключения…";
    disconnect => "Disconnect…", "Отключиться…";

    console_name(n) => "Console {n}", "Консоль {n}";
    unsaved_sql => "You have unsaved SQL.", "Есть несохранённый SQL.";
    busy_close => "A query is running. Closing this tab will discard its result.", "Запрос ещё выполняется. При закрытии его результат будет потерян.";
    busy_unsaved => "You have unsaved SQL. Closing this tab will also discard the running query’s result.", "Есть несохранённый SQL. При закрытии результат выполняющегося запроса будет потерян.";
    save_file => "Save to file", "Сохранить в файл";
    keep_history => "Keep in history", "Оставить в истории";
    discard => "Don’t save", "Не сохранять";
    close_question(name) => "Close “{name}”?", "Закрыть «{name}»?";
    copy_title(name) => "{name} · copy", "{name} · копия";
    console_title => "Console name", "Название консоли";
    open_sql_dialog => "Open SQL…", "Открыть SQL…";
    save_sql => "Save SQL", "Сохранить SQL";
    save_sql_as => "Save SQL as…", "Сохранить SQL как…";
    rename => "Rename", "Переименовать";
    duplicate => "Duplicate", "Дублировать";
    refresh_data => "Refresh data", "Обновить данные";
    unpin => "Unpin", "Открепить";
    pin => "Pin", "Закрепить";
    move_left => "Move left", "Сдвинуть влево";
    move_right => "Move right", "Сдвинуть вправо";
    close_tab => "Close tab", "Закрыть вкладку";
    close_others => "Close other tabs", "Закрыть остальные вкладки";
    recently_closed => "Recently closed", "Недавно закрытые";
    save_tabs_dialog => "Save tab set…", "Сохранить набор вкладок…";
    open_tabs_dialog => "Open tab set…", "Открыть набор вкладок…";
    compact => "Compact", "Компактно";
    normal => "Normal", "Обычно";

    history_dir => "Missing history directory", "Нет папки истории";
    history_in_use => "History is in use by another window", "Историю уже использует другое окно";
    history_version => "Unknown history version", "Неизвестная версия истории";
    history_write => "Could not write tab history", "Ошибка записи истории";

    table_unavailable => "Table unavailable", "Таблица недоступна";
    refresh_retry => "Refresh the catalog and try again.", "Обновите каталог и попробуйте снова.";


    select_sql => "Choose a .sql file", "Выберите файл .sql";
    read_sql => "Could not read SQL as UTF-8", "Не удалось прочитать SQL в UTF-8";
    require_extension(ext) => "File must end in .{ext}", "Требуется расширение .{ext}";
    file_changed => "File changed outside DB Hero. Use “Save SQL as…” to save a copy.", "Файл изменён вне DB Hero. Используйте «Сохранить SQL как…».";
    choose_folder => "Choose a folder", "Укажите папку";
    file_error => "Could not process file", "Не удалось обработать файл";
    open_tabs => "Open tab set", "Открыть набор вкладок";
    open_sql => "Open SQL", "Открыть SQL";
    save_tabs_question => "Save tabs for this connection?", "Сохранить вкладки этого подключения?";
    save_tabs_warning => "The .dbhero file will contain object names and plain SQL text, including any secrets in queries. Results and connection credentials are excluded.", "В файл .dbhero попадут названия объектов и открытый текст SQL, включая возможные секреты в запросах. Результаты и параметры входа не сохраняются.";
    choose_file => "Choose file", "Выбрать файл";
    wrong_database => "This tab set belongs to a different database", "Набор сохранён для другой базы данных";
    partial_restore => "Some tabs could not be opened", "Набор открыт частично";
    missing_objects(missing) => "Missing objects: {missing}", "Не найдено объектов: {missing}";

    filter => "Filter", "Фильтр";
    elapsed(ms) => "{ms} ms", "{ms} мс";
    copy_value => "Copy value", "Копировать значение";
    copy_row => "Copy row", "Копировать строку";
    copy_column => "Copy column name", "Копировать имя столбца";
    ascending => "Sort ascending", "По возрастанию";
    descending => "Sort descending", "По убыванию";
    reset_sort => "Clear sorting", "Сбросить сортировку";
    result => "Result", "Результат";
    plan => "Plan", "План";
    preview(count) => "{count} · first 200", "{count} · первые 200";
    copy => "Copy", "Копировать";
    copied => "Copied", "Скопировано";
    record => "Record", "Запись";
    export => "Export", "Экспорт";
    query_running => "Running query…", "Выполняется запрос…";
    run_hint => "Press Ctrl+Enter to run a query", "Выполните запрос с помощью Ctrl+Enter";
    visible(count) => "Visible · {count}", "Видимые · {count}";
    whole_table => "Entire table", "Вся таблица";
    whole_query => "Entire query", "Весь запрос";
    save_dialog => "Save…", "Сохранить…";
    export_all => "Runs the last query again without grid filters or sorting. SQL LIMIT still applies.", "Последний запрос выполнится заново без фильтра и сортировки сетки. LIMIT в SQL сохранится.";
    export_preview => "Exports filtered and sorted rows from the first 200 rows.", "Только строки из первых 200 с учётом фильтра и сортировки.";
    export_visible => "Exports the filtered and sorted result.", "Строки из результата с учётом фильтра и сортировки.";
    export_progress(count) => "Export · {count} rows", "Экспорт · {count} строк";
    cancelling => "Cancelling…", "Отмена…";
    cancel_export => "Cancel", "Отменить";
    export_saved(file,count) => "{file} · rows saved: {count}", "{file} · сохранено строк: {count}";
    export_cancelled => "Export cancelled", "Экспорт отменён";
    export_error(err) => "Export failed · {err:#}", "Ошибка экспорта · {err:#}";

    node_type => "Missing plan node type", "У узла нет типа";
    no_plan => "PostgreSQL returned no plan", "PostgreSQL не вернул план";
    no_plan_tree => "Missing plan tree in response", "В ответе нет дерева плана";
    enter_select => "Enter a SELECT statement to see its plan", "Введите SELECT для построения плана";
    estimate => "EXPLAIN · estimate", "EXPLAIN · оценка";
    analyze => "EXPLAIN ANALYZE · execute", "EXPLAIN ANALYZE · выполнить";
    analyze_question => "Run EXPLAIN ANALYZE?", "Выполнить EXPLAIN ANALYZE?";
    analyze_notice => "PostgreSQL will run the entire query in read-only mode without the preview limit. This may put extra load on the server.", "PostgreSQL выполнит весь запрос в режиме чтения без ограничения предпросмотра. Это может создать нагрузку на сервер.";
    building_plan => "Building plan…", "Построение плана…";
    plan_ms(ms) => "{ms:.3} ms", "{ms:.3} мс";
    planning => "Planning", "Планирование";
    execution => "Execution", "Выполнение";
    estimate_only => "Estimate only", "Оценка без выполнения";
    operation => "Operation", "Операция";
    estimated_rows => "Est. rows", "Оценка строк";
    actual => "Actual", "Факт";
    loops => "Loops", "Циклы";
    time_ms => "Time, ms", "Время, мс";
    cost => "Cost", "Стоимость";
    plan_hint => "Rows per loop · total time includes all loops and child nodes", "Строки за цикл · время за все циклы с дочерними узлами";
    node_hint => "Select a node to see details", "Нажмите на узел для просмотра деталей";

    object_missing(name) => "Object {name} is unavailable. Close its tab and refresh again.", "Объект {name} недоступен. Закройте его вкладку и повторите обновление.";
    load_structure => "Load structure", "Загрузить структуру";
    extension(ext) => "Use the .{ext} extension", "Укажите расширение .{ext}";
    column_count_changed => "Column count changed", "Изменилось количество столбцов";
    sheet_full => "Excel worksheet is full. Choose CSV or JSON for larger exports.", "Лист Excel заполнен. Для большего объёма выберите CSV или JSON.";
    too_many_columns => "Too many columns for Excel", "Слишком много столбцов для Excel";

    file_path => "File path", "Путь к файлу";
    server_name => "Server name", "Имя сервера";
    port => "Port", "Порт";
    database => "Database", "База данных";
    username => "Username", "Пользователь";
    password => "Password", "Пароль";
    system_ca => "System certificate authorities", "Системные центры сертификации";
    cert_chain => "PEM certificate and chain", "Сертификат и цепочка PEM";
    pem_key => "PEM private key", "Закрытый ключ PEM";
    pfx_container => ".p12 or .pfx file", "Контейнер .p12 или .pfx";
    if_set => "If set", "Если задан";
    resolve_host => "Resolve from hostname", "Автоматически по имени хоста";
    app_name => "Application name", "Имя приложения";
    seconds => "Seconds", "В секундах";
    milliseconds => "Milliseconds", "В миллисекундах";
    use_db_name => "Use database name", "Автоматически по имени базы";
    choose_sqlite => "Choose a SQLite file", "Выберите файл SQLite";
    check_port => "Check the port number", "Проверьте порт";
    invalid_ip => "Invalid IP address", "Неверный IP-адрес";
    check_timeout => "Check the connection timeout", "Проверьте тайм-аут подключения";
    check_query_timeout => "Check the query timeout", "Проверьте тайм-аут запроса";
    check_keepalive => "Check the keepalive interval", "Проверьте интервал keepalive";
    driver_unavailable => "Driver unavailable", "Драйвер недоступен";
    reading_profile => "Reading profile…", "Чтение профиля…";
    delete_question => "Delete saved connection?", "Удалить сохранённое подключение?";
    delete_notice => "The profile and credentials will be deleted. Open tabs will stay open.", "Профиль и данные входа будут удалены. Открытые вкладки останутся.";
    delete => "Delete", "Удалить";

    testing => "Testing connection…", "Проверка соединения…";
    connected(detail) => "Connected · {detail}", "Подключено · {detail}";
    connected_objects(count) => "Connected · objects: {count}", "Соединение установлено · объектов {count}";
    saved_profiles => "Saved", "Сохранённые";
    new_connection => "New connection", "Новое подключение";
    planned_drivers => "Planned drivers", "Драйверы в планах";
    delete_profile => "Delete profile", "Удалить профиль";
    browse => "Browse", "Обзор";
    general => "General", "Основные";
    advanced => "Advanced", "Дополнительно";
    demo_sqlite => "In-memory SQLite · shop_demo", "SQLite в памяти · shop_demo";
    demo_description => "Explore customers, orders, indexes, relationships, a view and a trigger. The demo is read-only.", "Таблицы клиентов и заказов, индексы, связи, представление и триггер. Данные доступны только для чтения.";
    name => "Name", "Название";
    file => "File", "Файл";
    file_read_only => "The file opens in read-only mode.", "Файл открывается только для чтения.";
    host => "Host", "Хост";
    credentials_hint => "Credentials are saved only in the system keychain. Leave the database password blank for certificate authentication.", "Логин и пароли сохраняются только в системном хранилище. Для входа по сертификату пароль базы можно не указывать.";
    tls_disable => "No TLS. Use only on a trusted network or through a tunnel.", "Соединение без TLS. Используйте только в доверенной сети или через туннель.";
    tls_allow => "Try without TLS first. If the server refuses, try again with TLS.", "Сначала без TLS. При отказе сервера возможна повторная попытка с TLS.";
    tls_prefer => "Try TLS first. Connect without encryption if the server does not support TLS.", "Сначала TLS. Если сервер не поддерживает TLS, соединение будет открытым.";
    tls_require => "TLS required. Without a CA file, the server certificate is not verified.", "Требуется TLS. Без файла CA сертификат сервера не проверяется.";
    tls_verify_ca => "Verify the server certificate chain. Skip hostname verification.", "Проверяется цепочка доверия сервера. Имя хоста не проверяется.";
    tls_verify_full => "Verify the certificate chain and match the certificate to the Host field.", "Проверяются цепочка доверия и имя сервера из поля «Хост».";
    root_pem => "Root CA · PEM", "Корневой CA · PEM";
    ca_hint => "A CA file replaces system roots and enables chain verification for TLS in allow, prefer and require modes.", "Файл CA заменяет системные корни. В allow, prefer и require при TLS он включает проверку цепочки.";
    client_cert => "Client certificate", "Сертификат клиента";
    none => "None", "Нет";
    pem_pair => "PEM + key", "PEM + ключ";
    cert_pem => "Certificate · PEM", "Сертификат · PEM";
    private_key => "Private key", "Закрытый ключ";
    key_password => "Key password", "Пароль ключа";
    container_file => "P12 / PFX file", "Файл P12 / PFX";
    container_password => "Container password", "Пароль контейнера";
    connect_ip => "Connection IP", "IP для соединения";
    ssh_hint => "For an SSH tunnel, enter 127.0.0.1 here and the name on the certificate in Host.", "Для SSH-туннеля укажите здесь 127.0.0.1, а в поле «Хост» — имя из сертификата.";
    connect_seconds => "Connect timeout, s", "Подключение, с";
    query_ms => "Query timeout, ms", "Запрос, мс";
    keepalive => "TCP keepalive, s", "TCP keepalive, с";
    zero_disables => "Set a value to zero to disable the query timeout or TCP keepalive.", "Ноль отключает ограничение времени запроса или TCP keepalive.";
    send_sni => "Send server name (SNI)", "Передавать имя сервера (SNI)";
    sni_disabled => "Server name (SNI) disabled", "Имя сервера (SNI) отключено";
    test => "Test", "Проверить";
    save_profile => "Save profile", "Сохранить профиль";
    session_only => "Session only", "Только сеанс";
    connect => "Connect", "Подключиться";

    no_home => "Home directory not found", "Не найден домашний каталог";
    check_profiles => "Check the format of databases.json", "Проверьте формат databases.json";
    read_profiles => "Could not read databases.json", "Ошибка чтения databases.json";
    config_path => "Invalid configuration path", "Ошибка пути конфигурации";
    write_profiles => "Could not update databases.json", "Не удалось обновить databases.json";
    vault_unavailable => "System keychain unavailable", "Системное хранилище недоступно";
    unlock_vault => "Unlock the system keychain or enter your credentials again.", "Не удалось получить данные входа. Разблокируйте хранилище или введите их заново.";
    read_credentials => "Could not read credentials", "Невозможно прочитать данные входа";
    settings_changed => "Settings changed outside DB Hero. Enter your credentials again.", "Настройки изменились вне DB Hero. Введите данные входа заново.";
    profile_exists => "Profile ID already in use", "Идентификатор профиля уже занят";
    profile_changed => "Profile changed. Reopen connection settings.", "Профиль уже изменён. Откройте настройки заново.";
    save_credentials => "Could not save credentials. Unlock the system keychain or choose “Session only”.", "Не удалось сохранить данные входа. Разблокируйте системное хранилище или выберите «Только сеанс».";
    delete_credentials => "Could not delete credentials from the system keychain", "Не удалось удалить данные входа из системного хранилища";
    profile_removed => "Profile already deleted", "Профиль уже удалён";

    columns => "Columns", "Столбцы";
    keys => "Keys", "Ключи";
    indexes => "Indexes", "Индексы";
    foreign_keys => "Foreign keys", "Внешние ключи";
    references => "Incoming references", "Входящие связи";
    constraints => "Constraints", "Ограничения";
    triggers => "Triggers", "Триггеры";
    open_sqlite => "Could not open SQLite file", "Не удалось открыть файл SQLite";
    expect_sqlite => "Expected SQLite", "Ожидается SQLite";
    views => "Views", "Представления";
    tables => "Tables", "Таблицы";
    enter_sql => "Enter a SQL query", "Введите SQL-запрос";
    one_statement => "Only one read-only statement is allowed", "Доступен один запрос на чтение";
    functions => "Functions", "Функции";
    procedures => "Procedures", "Процедуры";
    aggregates => "Aggregates", "Агрегаты";
    window_functions => "Window functions", "Оконные функции";
    types => "Types", "Типы";
    domains => "Domains", "Домены";
    sequences => "Sequences", "Последовательности";
    operators => "Operators", "Операторы";
    collations => "Collations", "Правила сортировки";
    extensions => "Extensions", "Расширения";
    modules => "Modules", "Модули";
    storage_classes => "Storage classes", "Классы хранения";
    invalid_page => "Invalid page", "Неверная страница";
    pg_category => "Category unavailable for PostgreSQL", "Категория недоступна для PostgreSQL";
    sqlite_category => "Category unavailable for SQLite", "Категория недоступна для SQLite";

    required_fields => "Enter host, username and database", "Укажите хост, пользователя и базу";
    port_range => "Port must be between 1 and 65535", "Порт должен быть от 1 до 65535";
    timeout_positive => "Connection timeout must be greater than zero", "Тайм-аут соединения должен быть больше нуля";
    timeout_large => "Query timeout is too large", "Слишком большой тайм-аут запроса";
    binding_tls => "Required channel binding needs mandatory TLS", "Обязательная привязка канала требует обязательного TLS";
    expect_pg => "Expected PostgreSQL", "Ожидается PostgreSQL";
    missing_tls => "Missing TLS configuration", "Нет конфигурации TLS";
    no_tls => "Connected without TLS", "Соединение установлено без TLS";
    using_cert => " · client certificate", " · клиентский сертификат";
    missing_parameters => "Missing query parameters", "Параметры запроса не заданы";
    materialized_views => "Materialized views", "Материализованные представления";
    foreign_tables => "Foreign tables", "Внешние таблицы";
    partitioned_tables => "Partitioned tables", "Секционированные таблицы";

    read_cert => "Could not read certificate file", "Не удалось прочитать файл сертификатов";
    no_pem => "File contains no PEM certificates", "В файле нет сертификатов PEM";
    read_key => "Could not read private key", "Не удалось прочитать закрытый ключ";
    invalid_pem => "Invalid private key PEM", "Повреждён PEM закрытого ключа";
    invalid_pkcs8 => "Invalid PKCS#8 format", "Неверный формат PKCS#8";
    check_pkcs8 => "Check the password and format of the encrypted PKCS#8 key", "Проверьте пароль и формат зашифрованного ключа PKCS#8";
    pem_required => "A PEM key is required (PKCS#8, RSA or EC). Use PKCS#8 for encrypted keys.", "Нужен ключ PEM (PKCS#8, RSA или EC). Для шифрования используйте PKCS#8.";
    provide_cert => "Provide both a client certificate and a private key", "Укажите клиентский сертификат и закрытый ключ";
    client_certificate => "Client certificate", "Клиентский сертификат";
    read_pfx => "Could not read PFX / P12 file", "Не удалось прочитать контейнер PFX / P12";
    open_pkcs12 => "Could not open PKCS#12. Check the file and password.", "Невозможно открыть PKCS#12. Проверьте файл и пароль.";
    no_keypair => "PKCS#12 contains no certificate with a private key", "В PKCS#12 нет сертификата с закрытым ключом";
    root_ca => "Root CA", "Корневой CA";
    invalid_ca => "Invalid CA", "Недопустимый CA";
    no_trust => "No trusted certificates found. Specify a CA file.", "Не найдены доверенные сертификаты. Укажите файл CA.";
    key_mismatch => "Client certificate and private key do not match", "Клиентский сертификат и ключ несовместимы";

    schema => "schema", "схема";
    type_hint => "type", "тип";
    function_hint => "function", "функция";
    operator_hint => "operator", "оператор";
    database_hint => "database", "база";
    cursor_hint => "cursor", "курсор";
    collection_hint => "collection", "коллекция";
    dialect_connected => " · connected", " · подключено";
    dialect_editor => " · editor", " · редактор";
}
