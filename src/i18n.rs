use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Ru,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::En, Self::Ru];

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

    pub(crate) fn current() -> Self {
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

    run => "Run", "Выполнить";
    completion_hint => "Suggestions · Ctrl+Space", "Подсказки · Ctrl+Space";
    history => "History", "История";
    open => "Open", "Открыть";
    save => "Save", "Сохранить";
    empty_history => "Queries you run will appear here", "Здесь появятся выполненные запросы";
    executing => "Executing…", "Выполнение…";
    demo => "Demo database", "Демобаза";
    read_only => "Read only", "Только чтение";
    console_idle => "Connects on first run", "Подключение при запуске запроса";
    console_live => "Session active", "Сеанс активен";
    console_disconnect => "Disconnect session", "Отключить сеанс";
    console_disconnected => "The session ended. Check the last command before running it again. The next run will start a new session.", "Сеанс завершён. Проверьте результат последней команды перед повтором. Следующий запуск откроет новый сеанс.";
    console_discard => "End this SQL session?", "Завершить сеанс SQL?";
    console_discard_detail => "Temporary tables and session settings will be lost. Open transactions may be rolled back.", "Временные таблицы и настройки сеанса будут потеряны. Незавершённые транзакции могут быть отменены.";
    console_status => "Status", "Статус";
    console_ok => "Command completed", "Команда выполнена";
    console_affected => "Rows affected", "Затронуто строк";
    console_transaction => "Open transaction", "Открыта транзакция";
    er_diagram => "ER diagram", "ER-диаграмма";
    er_find => "Find table or column", "Таблица или столбец";
    er_find_next => "Next match (Enter)", "Следующее совпадение (Enter)";
    er_find_prev => "Previous match", "Предыдущее совпадение";
    er_zoom_in => "Zoom in", "Увеличить";
    er_zoom_out => "Zoom out", "Уменьшить";
    er_fit => "Fit diagram to window", "Вписать диаграмму в окно";
    er_layout => "Arrange tables automatically", "Расставить таблицы автоматически";
    er_keys => "Keys only", "Только ключи";
    er_show_all => "Show all columns", "Показать все столбцы";
    er_export => "Export diagram as SVG", "Экспортировать диаграмму в SVG";
    er_exported => "Diagram saved", "Диаграмма сохранена";
    er_empty => "No visible tables in this selection.", "Нет доступных таблиц в выбранной области.";
    er_limit => "Part of the catalog is shown. Open a table diagram for its direct neighbors.", "Показана часть каталога. Откройте диаграмму конкретной таблицы, чтобы увидеть её связи.";
    er_open_match(table) => "Open {table} and its relationships (Enter)", "Открыть {table} и её связи (Enter)";
    er_help => "Drag to pan or move a table. Scroll to zoom. Double-click a table to open it.", "Перетаскивайте фон или таблицу. Колесо меняет масштаб. Двойной щелчок открывает таблицу.";
    er_related => "Related tables", "Связанные таблицы";
    er_collapse => "Show fewer columns", "Свернуть столбцы";
    er_no_keys => "No key columns", "Нет ключевых столбцов";
    er_link => "Foreign key", "Внешний ключ";
    er_copy_join => "Copy join condition", "Копировать условие JOIN";
    er_open_join => "Open JOIN in new console", "Открыть JOIN в новой консоли";
    er_next_link => "Next relationship", "Следующая связь";
    er_prev_link => "Previous relationship", "Предыдущая связь";
    er_legend => "PK – primary key    FK – foreign key\n● NOT NULL    ○ NULL\nA fork means many, a bar means one, a circle means optional.", "PK — первичный ключ    FK — внешний ключ\n● NOT NULL    ○ NULL\nРазвилка — много, черта — один, кружок — связь необязательна.";
    er_reset_zoom => "Actual size", "Исходный масштаб";
    er_no_columns => "No columns available", "Нет доступных столбцов";
    er_more(n) => "Show {n} more", "Показать ещё {n}";
    er_missing => "Table missing. Refresh the catalog.", "Таблица не найдена. Обновите каталог.";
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
    search_invalid => "Enter up to 1,024 bytes of the name.", "Введите до 1024 байт имени.";
    catalog_prefix => "Search database by prefix", "Поиск в базе по началу имени";
    catalog_local => "Filter loaded objects", "Фильтр загруженных объектов";
    catalog_prefix_hint => "Search tables, columns and routines by prefix. Click to filter loaded objects.", "Поиск таблиц, столбцов и подпрограмм по началу имени. Нажмите для фильтра по загруженным объектам.";
    catalog_local_hint => "Filter loaded objects by substring. Click to search the database.", "Фильтр по подстроке среди загруженных объектов. Нажмите для поиска в базе.";
    catalog_searching => "Searching…", "Поиск…";
    catalog_no_matches => "No matches", "Совпадений нет";
    catalog_open_match => "Open object", "Открыть объект";
    match_missing(name) => "Could not find {name} in the refreshed catalog.", "В обновлённом каталоге нет объекта {name}.";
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
    catalog_unavailable => "Could not load objects", "Не удалось загрузить объекты";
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
    script_console => "Open script in new console", "Открыть скрипт в новой консоли";
    ms_no_script => "No script available. Check VIEW DEFINITION permissions. Encrypted modules and some special table or type definitions cannot be scripted.", "Скрипт недоступен. Проверьте право VIEW DEFINITION. Зашифрованные модули и некоторые специальные таблицы и типы не поддерживаются.";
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

    elapsed(ms) => "{ms} ms", "{ms} мс";
    copy_value => "Copy value", "Копировать значение";
    copy_row => "Copy row", "Копировать строку";
    copy_column => "Copy column name", "Копировать имя столбца";
    ascending => "Sort ascending", "По возрастанию";
    descending => "Sort descending", "По убыванию";
    reset_sort => "Clear sorting", "Сбросить сортировку";
    result => "Result", "Результат";
    plan => "Plan", "План";
    copy => "Copy", "Копировать";
    copied => "Copied", "Скопировано";
    record => "Record", "Запись";
    export => "Export", "Экспорт";
    query_running => "Running query…", "Выполняется запрос…";
    run_hint => "Run query", "Выполнить запрос";
    visible(count) => "Visible · {count}", "Видимые · {count}";
    whole_table => "Entire table", "Вся таблица";
    whole_query => "Entire query", "Весь запрос";
    export_scope => "Rows to export", "Какие строки выгрузить";
    export_table_hint => "Reads all pages with the current server filters.", "Все страницы с учётом фильтров на сервере.";

    export_all => "Runs the last query again without grid filters or sorting. SQL LIMIT still applies.", "Последний запрос выполнится заново без фильтра и сортировки сетки. LIMIT в SQL сохранится.";
    export_snapshot => "All rows from this result, in the original order. The SQL won’t run again.", "Все строки этого результата в исходном порядке. SQL повторно не выполнится.";
    export_preview => "Only the current page with its filters and sort order.", "Текущая страница с учётом фильтра и сортировки.";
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
    estimate => "EXPLAIN · estimate", "EXPLAIN · оценка";
    analyze => "EXPLAIN ANALYZE · execute", "EXPLAIN ANALYZE · выполнить";
    analyze_question => "Run EXPLAIN ANALYZE?", "Выполнить EXPLAIN ANALYZE?";
    analyze_notice => "PostgreSQL will execute the statement in this session. Writes and function calls can change your data.", "PostgreSQL выполнит команду в текущем сеансе. Запись и вызовы функций могут изменить данные.";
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
    ms_auth => "Authentication", "Авторизация";
    ms_transport => "Protocol", "Протокол";
    ms_local => "Shared memory", "Общая память";
    ms_local_hint => "Local SQL Server only. Use . or .\\SQLEXPRESS. Requires Microsoft ODBC Driver 17 or 18.", "Только локальный SQL Server. Укажите . или .\\SQLEXPRESS. Нужен Microsoft ODBC Driver 17 или 18.";
    ms_instance => "Local instance", "Экземпляр";
    ms_odbc_missing => "Shared memory requires Microsoft ODBC Driver 18 or 17 for SQL Server (x64). TCP/IP works without ODBC.", "Для общей памяти нужен Microsoft ODBC Driver 18 или 17 for SQL Server (x64). TCP/IP работает без ODBC.";
    ms_local_failed => "SQL Server did not confirm Shared Memory. The connection was closed.", "SQL Server не подтвердил транспорт Shared Memory. Соединение закрыто.";
    ms_default_db => "Login’s default database", "База по умолчанию для этого логина";
    ms_integrated_hint => "Uses your current Windows account. No password is stored.", "Используется текущая учётная запись Windows. Пароль не сохраняется.";
    ms_windows_only => "Windows authentication and shared memory are available on Windows only.", "Вход через Windows и общая память доступны только в Windows.";
    ms_required => "Enter a server name and, for SQL authentication, a username.", "Укажите сервер и, для входа по SQL, имя пользователя.";
    ms_plan_question => "Run the batch and collect the actual execution plan?", "Выполнить пакет и получить фактический план?";
    ms_plan_warning => "SQL Server will execute the SQL in this session. Writes take effect as usual. For a plan without execution choose Estimated plan.", "SQL Server выполнит команды в этом сеансе. Изменения данных вступят в силу как при обычном запуске. Для просмотра без выполнения выберите расчётный план.";
    ms_estimate => "Estimated plan", "Расчётный план";
    ms_actual => "Actual plan", "Фактический план";
    ms_no_plan => "SQL Server returned no XML plan for this batch.", "SQL Server не вернул XML-план для этого пакета.";
    ms_plan_directive => "Select one batch without GO or SHOWPLAN. Turn off manual SHOWPLAN first.", "Выберите один пакет без GO или SHOWPLAN. Сначала выключите ручной режим SHOWPLAN.";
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
    show_saved_connections => "Show saved connections in Objects", "Показывать сохранённые подключения в «Объектах»";
    show_saved_connections_note => "DB Hero connects only when you click a profile.", "DB Hero подключается к базе только при нажатии на профиль.";
    edit_connection => "Edit connection", "Изменить подключение";
    new_connection => "New connection", "Новое подключение";
    planned_drivers => "Planned drivers", "Драйверы в планах";
    cql_keyspace => "Keyspace", "Пространство ключей";
    cql_metadata => "Unexpected Cassandra schema response.", "Неожиданный формат метаданных Cassandra.";
    cassandra_connection => "Enter a CQL endpoint, usually on port 9042. Leave the username and password empty for anonymous access. The default keyspace is system.", "Укажите адрес CQL, обычно это порт 9042. Для анонимного доступа оставьте имя и пароль пустыми. Пространство ключей по умолчанию — system.";
    cql_invalid_credentials => "Enter a Cassandra username or clear the password for anonymous access.", "Укажите пользователя Cassandra или очистите пароль для анонимного доступа.";
    cql_scan => "Use a table tab to browse data. Run CQL in a console.", "Для просмотра откройте таблицу. Запускайте CQL в консоли.";
    cql_filter => "Enter a CQL value that matches the column type. Use the console for collection and null predicates.", "Введите значение CQL подходящего типа. Условия для коллекций и NULL задавайте в консоли.";
    clickhouse_connection => "Use the HTTP interface. HTTPS usually uses port 8443. For local HTTP, select disable under SSL / TLS to switch to 8123.", "Используйте интерфейс HTTP. Для HTTPS обычно нужен порт 8443. Для локального HTTP выберите disable на вкладке SSL / TLS, порт сменится на 8123.";
    delete_profile => "Delete profile", "Удалить профиль";
    browse => "Browse", "Обзор";
    general => "General", "Основные";
    advanced => "Advanced", "Дополнительно";
    demo_sqlite => "In-memory SQLite · shop_demo", "SQLite в памяти · shop_demo";
    demo_description => "Try queries, edit rows or create tables. Changes disappear when you disconnect.", "Выполняйте запросы, редактируйте строки и создавайте таблицы. При отключении изменения исчезнут.";
    name => "Name", "Название";
    file => "File", "Файл";
    sqlite_file_hint => "Open an existing file or create one. Right-click main in Objects to create a table.", "Откройте файл или создайте новый. Для создания таблицы нажмите правой кнопкой на main в дереве объектов.";
    sqlite_read_only => "The SQLite file is read-only.", "Файл SQLite доступен только для чтения.";
    ddl_step(n) => "DDL statement {n}", "Оператор DDL №{n}";
    sqlite_new_file => "Create database file…", "Создать файл базы…";
    sqlite_file_exists => "This file already exists. Open it with Browse or choose another name.", "Такой файл уже существует. Откройте его через «Обзор» или выберите другое имя.";
    sqlite_file_created => "Database file created. Click Connect to open it.", "Файл базы создан. Нажмите «Подключиться», чтобы открыть его.";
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

    query_cancelled => "Query cancelled", "Запрос отменён";
    query_timeout => "Query timed out", "Превышено время выполнения запроса";
    clickhouse_invalid_response => "Invalid ClickHouse response. Check the HTTP port and response format.", "Некорректный ответ ClickHouse. Проверьте порт HTTP и формат ответа.";
    schema_missing(name) => "Schema “{name}” is unavailable. Select another schema.", "Схема «{name}» недоступна. Выберите другую схему.";
    context_changed => "The database or search path changed. Run the query again before paging or exporting.", "База или путь поиска схем изменились. Выполните запрос заново перед переходом по страницам или экспортом.";
    no_schema_change => "This connection uses the database’s default schema.", "Это подключение использует схему базы по умолчанию.";
    blocked_sql => "Only a single read-only SELECT is allowed. Check the syntax and the selected database.", "Разрешён один запрос SELECT на чтение. Проверьте синтаксис и базу данных.";
    invalid_server_tls => "Check the TLS mode and CA file.", "Проверьте режим TLS и файл CA.";
    results_from(n) => "Results from #{n}", "Результаты с №{n}";

    db_events => "Events", "События";
    synonyms => "Synonyms", "Синонимы";

    server_access_hint => "Editing rows and creating tables require write privileges. Saved credentials go to the system keychain.", "Для правки строк и создания таблиц нужны соответствующие права. Логин и пароль сохраняются в системном хранилище.";
    tls_no_verify => "TLS is required. The server certificate is not verified. Use only on a trusted network or through a tunnel.", "TLS обязателен. Сертификат сервера не проверяется. Используйте только в доверенной сети или через туннель.";
    statement_timeout_hint => "Use 0 for no query timeout.", "Ноль отключает ограничение времени запроса.";

    default_schema(path) => "Default · {path}", "По умолчанию · {path}";
    use_schema => "Use in current console", "Выбрать в текущей консоли";
    schema_console => "New console in this schema", "Новая консоль в этой схеме";

    query_params => "Query parameters", "Параметры запроса";
    run_as_written => "Run as written", "Выполнить без подстановки";
    param_value => "Value", "Значение";
    text_value => "Text", "Текст";
    number_value => "Number", "Число";
    bad_value(name) => "Invalid value for {name}", "Проверьте значение параметра {name}";
    stop_query => "Stop", "Остановить";
    stopping => "Stopping…", "Останавливаю…";
    failed_statement(n,error) => "Statement {n} · {error}", "Запрос {n} · {error}";
    sql_location(line,column,error) => "Line {line}, column {column} · {error}", "Строка {line}, столбец {column} · {error}";
    script_hint => "Run script or selection · Ctrl+Shift+Enter", "Выполнить скрипт или выделение · Ctrl+Shift+Enter";
    previous_result => "Previous result", "Предыдущий результат";
    loading_more_rows => "Loading remaining rows…", "Загружаются остальные строки…";
    pin_result => "Pin result in this console", "Закрепить результат в этой консоли";
    unpin_result => "Unpin result", "Открепить результат";
    page_range(page,start,end) => "Page {page} · {start}–{end}", "Стр. {page} · {start}–{end}";
    page_rows(n) => "{n} rows", "{n} строк";
    page_first => "First page", "Первая страница";
    page_prev => "Previous page · Page Up", "Предыдущая страница · Page Up";
    page_next => "Next page · Page Down", "Следующая страница · Page Down";
    page_size => "Rows per page", "Строк на странице";

    contains_text => "Contains", "Содержит";
    server_filter => "Filter column…", "Фильтр по столбцу…";
    filter_value => "Filter by this value", "Оставить строки с этим значением";
    clear_filters => "Clear filters", "Сбросить фильтры";
    filter_applied => "Server filters", "Фильтры на сервере";
    apply_filter => "Apply", "Применить";
    open_related(name) => "Related rows · {name}", "Связанные строки · {name}";
    unstable_page => "No primary key. Page order may change.", "Нет первичного ключа. Порядок строк на страницах может меняться.";
    loaded_rows_only => "Search this page", "Поиск на странице";
    copy_area => "Copy selection", "Копировать выделение";
    copy_headings => "Copy with headers", "Копировать с заголовками";

    cell_value => "Value", "Значение";
    pretty_value => "Format JSON and XML", "Форматировать JSON и XML";

    format_hint => "Format SQL or selection · Ctrl+Alt+L", "Форматировать SQL или выделение · Ctrl+Alt+L";
    format_unsafe => "Could not preserve all SQL tokens. The editor was left unchanged.", "Не удалось сохранить все элементы SQL. Текст остался без изменений.";

    no_definition => "Could not identify a unique object at the cursor.", "Не удалось однозначно определить объект под курсором.";
    go_to_object => "Open definition · F12 or Ctrl+click", "Открыть определение · F12 или Ctrl+щелчок";

    auto_schema(name) => "Auto · {name}", "Авто · {name}";
    insert_identifier => "Insert name into editor", "Вставить имя в редактор";
    where_console => "New console with WHERE", "Новая консоль с WHERE";
    search_queries => "Search SQL or schema", "Поиск по SQL или схеме";
    query_ok => "Success", "Успешно";
    query_failed => "Failed", "Ошибка";
    query_stopped => "Cancelled", "Отменён";
    history_open => "Open in a new console", "Открыть в новой консоли";
    history_session => "Runs in this console · current session", "Запуски этой консоли за сеанс";
    history_empty_filter => "No matching queries", "По этому запросу ничего не найдено";
    clear_runs => "Clear run history", "Очистить историю запусков";

    pin_column => "Pin to the left", "Закрепить слева";
    unpin_column => "Unpin column", "Открепить столбец";
    fit_column => "Fit to contents", "Подобрать ширину";
    hide_column => "Hide column", "Скрыть столбец";
    reset_columns => "Reset columns", "Сбросить вид столбцов";
    restore_columns(number) => "Show hidden columns ({number})", "Показать скрытые столбцы ({number})";
    column_size_hint => "Drag to resize · double-click to fit", "Потяните границу для изменения ширины или дважды нажмите для подбора";
    column_export_hint => "Full export includes hidden columns", "При полном экспорте выгрузятся и скрытые столбцы";

    grid_settings => "Results", "Результаты";
    row_density => "Row spacing in the grid and tree", "Высота строк в таблице и дереве";
    page_default => "Default rows per page", "Строк на странице по умолчанию";
    page_new_query => "Applies to new queries and newly opened tables. Existing results keep their current page.", "Применяется к новым запросам и открываемым таблицам. Текущие результаты сохраняют свою страницу.";
    auto_suggestions => "Show suggestions while typing", "Подсказки при вводе";
    local_validation => "Check syntax while typing", "Проверять синтаксис при вводе";
    format_uppercase => "Uppercase SQL keywords on format", "Ключевые слова в верхнем регистре при форматировании";
    format_spaces => "Indentation for SQL formatting", "Отступ при форматировании SQL";
    spaces_count(n) => "{n} spaces", "{n} пробела";
    on_setting => "On", "Вкл";
    off_setting => "Off", "Выкл";
    runs_kept => "Recent runs per console", "Последние запуски на консоль";
    runs_note => "The run list stays in memory. Tab drafts are saved separately.", "Список запусков хранится в памяти. Черновики вкладок сохраняются отдельно.";

    history_off => "Run history is turned off in Settings → General", "История запусков отключена в разделе «Настройки → Основные»";

    view_definition => "Show definition", "Показать определение";
    table_comment => "Table comment", "Комментарий к таблице";
    copy_table_comment => "Copy table comment", "Копировать комментарий таблицы";
    load_definition => "Loading definition…", "Загружаю определение…";
    definition_failed => "Could not load the definition. Check the connection, permissions and object name.", "Не удалось загрузить определение. Проверьте подключение, права и имя объекта.";

    next_signature => "Next overload · Ctrl+Shift+Space", "Следующая сигнатура · Ctrl+Shift+Пробел";

    editable_only => "DB Hero cannot guarantee rollback for this object. Use the SQL console to write to it.", "Для этого объекта DB Hero не может гарантировать откат. Выполните запрос в SQL-консоли.";
    edit_view_only => "Views are read-only in the grid. Open the underlying table to edit its rows.", "Представление доступно для просмотра. Для правки откройте исходную таблицу.";
    edit_table_only => "Open the table in Objects to add or edit rows.", "Чтобы добавить или изменить строки, откройте таблицу в дереве объектов.";
    edit_ambiguous => "More than one row matches the original values. No changes were saved. Use a unique key or a more specific query in the SQL console.", "Исходным значениям соответствует несколько строк. Правки не записаны. Добавьте уникальный ключ или уточните условие в SQL-консоли.";
    edit_match_all => "No primary key. DB Hero matches all original values and rolls back if more than one row matches.", "Нет первичного ключа. DB Hero сверит все исходные значения и отменит транзакцию при нескольких совпадениях.";
    edit_refresh => "The table structure or source changed. Reload the table before editing.", "Изменилась структура таблицы или источник. Обновите таблицу перед правкой.";
    edit_key_missing => "This row has a missing or ambiguous key. Reload the table.", "Ключ строки отсутствует или неоднозначен. Обновите таблицу.";
    edit_enum_value(name) => "Choose a listed value for “{name}”.", "Выберите значение из списка для «{name}».";
    edit_enum_missing => "No enum labels are available. Refresh the table structure.", "Нет доступных значений enum. Обновите структуру таблицы.";
    json_error(line, col) => "Invalid JSON at line {line}, column {col}", "Ошибка JSON в строке {line}, столбце {col}";
    json_format_large => "Indented JSON would exceed 16 MiB.", "Форматированный JSON превысит 16 МиБ.";
    json_open => "Open as JSON", "Открыть как JSON";
    json_edit => "Edit JSON", "Редактировать JSON";
    json_search => "Find a key or value", "Найти ключ или значение";
    json_jump => "Go to error", "К ошибке";
    json_format => "Format", "Форматировать";
    json_minify => "Compact", "Сжать";
    json_path => "Copy path", "Копировать путь";
    json_sql => "Copy SQL", "Копировать SQL";
    json_fragment => "Copy fragment", "Копировать фрагмент";
    json_copy => "Copy JSON", "Копировать JSON";
    json_tree => "Tree", "Дерево";
    json_text => "Source", "Текст";
    json_large => "Tree unavailable for this document. The complete text is on the right.", "Дерево недоступно для этого документа. Весь текст справа.";
    json_null => "This cell is SQL NULL. Type a JSON value to replace it.", "В ячейке SQL NULL. Для замены введите значение JSON.";
    json_default => "This field uses the database default.", "Используется значение по умолчанию из базы.";
    json_valid => "Valid JSON", "Корректный JSON";
    json_container_required => "This column requires a JSON object or array.", "В этом столбце допустим только объект или массив JSON.";
    json_object_required => "This column requires a JSON object.", "В этом столбце допустим только объект JSON.";
    json_array_required => "This column requires a JSON array.", "В этом столбце допустим только массив JSON.";
    json_scalar_required => "This column requires a JSON number or string.", "В этом столбце допустимо только число или строка JSON.";
    json_no_matches => "No matches", "Нет совпадений";
    json_checking => "Checking JSON…", "Проверка JSON…";
    json_reset => "Reset", "Сбросить";
    json_set_null => "Set SQL NULL", "Задать SQL NULL";
    json_stage => "Apply to draft", "В черновик";
    json_done => "Done", "Готово";
    enum_choose => "Choose a value", "Выберите значение";
    enum_search => "Find a value", "Найти значение";
    edit_json_error(name, details) => "“{name}” · {details}", "«{name}» · {details}";
    edit_hex(name) => "Use pairs of hexadecimal digits for “{name}”, starting with 0x.", "Для «{name}» укажите 0x и пары шестнадцатеричных цифр.";
    edit_conflict => "The row was changed or removed by another session. Reload it to see the current values.", "Другая сессия изменила или удалила строку. Обновите данные для сверки.";
    edit_count(n) => "One affected row expected, got {n}.", "Ожидалось изменение одной строки, затронуто {n}.";
    edit_failure(n) => "Change {n} failed.", "Не прошла правка № {n}.";
    edit_empty => "There are no pending changes.", "Нет изменений для записи.";
    edit_commit_unknown => "No commit confirmation. Check the data before retrying.", "Нет подтверждения COMMIT. Проверьте данные перед повторным запуском.";
    edit_stale => "Reload the table before editing again.", "Перед следующей правкой обновите данные.";

    edit_data => "Edit cell", "Изменить ячейку";
    edit_active => "Editing", "Правка";
    edit_manual => "Review before saving", "Запись с подтверждением";
    edit_insert_hint => "Add row · Insert", "Добавить строку · Insert";
    edit_delete_hint => "Delete row · Delete", "Удалить строку · Delete";
    edit_revert_hint(key) => "Revert row · {key}+Z", "Отменить правку строки · {key}+Z";
    edit_review_hint(key) => "Review SQL and commit · {key}+S", "Проверить SQL и записать · {key}+S";
    edit_cell_hint => "Double-click or F2 to edit", "Двойной щелчок или F2 для правки";
    edit_cell_keys => "Enter to stage · Tab for next cell · Esc to cancel", "Enter — в список · Tab — дальше · Esc — отмена";
    edit_null => "Set to NULL", "Установить NULL";
    edit_insert => "Add row", "Добавить";
    edit_update => "Edit row…", "Изменить строку…";
    edit_delete => "Delete row", "Удалить строку";
    edit_undo => "Revert row", "Вернуть строку";
    edit_reset => "Discard all", "Отменить всё";
    edit_apply => "Commit", "Записать";
    edit_progress => "Committing changes…", "Сохраняю изменения…";
    edit_wait => "Wait for the transaction to finish.", "Дождитесь завершения транзакции.";
    edit_confirm => "Review changes", "Проверка изменений";
    edit_row_title(n) => "Edit row {n}", "Изменить строку {n}";
    edit_add_title => "New row", "Новая строка";
    edit_stage => "Stage row", "Внести в список";
    edit_pending => "Review or discard the pending changes first.", "Сначала запишите или отмените правки.";
    edit_unsaved => "Closing will discard pending row changes. They are kept in memory only.", "При закрытии правки строк будут потеряны. Они хранятся только в памяти.";
    edit_discard_question => "Discard all pending row changes?", "Отменить все правки строк?";
    edit_warning => "One transaction. Triggers and foreign key cascades may affect other rows.", "Одна транзакция. Триггеры и каскадные связи могут затронуть другие строки.";
    edit_local => "Changes are local until you review and commit them.", "До проверки и записи изменения остаются в приложении.";
    edit_committed(n) => "Committed {n} changes", "Записано изменений — {n}";
    edit_summary(ins,upd,del) => "Insert {ins}   ·   Update {upd}   ·   Delete {del}", "Добавить {ins}   ·   Изменить {upd}   ·   Удалить {del}";
    edit_default => "Default", "По умолчанию";
    edit_required_value => "Required", "Обязательно";
    edit_original => "Restore the original value", "Вернуть исходное значение";
    edit_automatic => "Generated", "Вычисляется";
    edit_failed => "The transaction failed. Your changes are still available.", "Транзакция не выполнена. Правки остались в списке.";
    edit_rights => "PostgreSQL denied the change. Check this role’s privileges on the table, schema and sequence. Your edits are still pending.", "PostgreSQL отклонил изменение. Проверьте права роли на таблицу, схему и последовательность. Правки остались в списке.";
    edit_reload_error => "The commit succeeded. Reload the table to see the new data.", "Запись прошла. Обновите таблицу, чтобы получить новые данные.";
    edit_review_note => "Parameters are listed under each statement in binding order.", "Параметры указаны под каждым запросом в порядке подстановки.";

    access_methods => "Access methods", "Методы доступа";
    casts => "Casts", "Приведения типов";
    pg_languages => "Languages", "Языки";
    roles => "Roles", "Роли";
    tablespaces => "Tablespaces", "Табличные пространства";
    login_role => "Login", "С правом входа";
    group_role => "No login", "Без права входа";
    cast_implicit => "Implicit", "Неявное";
    cast_assignment => "Assignment", "При присваивании";
    cast_explicit => "Explicit", "Явное";
    database_objects => "Database objects", "Объекты базы";
    server_objects => "Server objects", "Объекты сервера";
    virtual_views => "Virtual views", "Виртуальные представления";
    sessions => "Sessions", "Сеансы";
    open_database => "Open database", "Открыть базу";
    database_console => "New console for database", "Новая SQL-консоль базы";
    database_load_error => "Could not open database", "Не удалось открыть базу";
    open_sessions => "Show sessions", "Показать сеансы";

    statistics => "Statistics", "Статистика";
    stats_overview => "Overview", "Обзор";
    stats_permitted => "All sessions in this database", "Все сеансы базы";
    stats_limited => "Only my sessions", "Только мои сеансы";
    stats_db_only => "Database totals only", "Только сводные данные";
    stats_permissions => "Refresh the object tree to check monitoring privileges.", "Обновите дерево объектов для проверки прав на мониторинг.";
    stats_detail => "View details", "Подробнее";
    stats_activity => "Active queries", "Активные запросы";
    stats_long => "Long transactions", "Длинные транзакции";
    stats_idle => "Idle in transaction", "Простой в транзакции";
    stats_waiting => "Waiting for a lock", "Ожидание блокировки";
    stats_locks => "Locks and blockers", "Блокировки и блокирующие сеансы";
    stats_all_locks => "Locks", "Блокировки";
    stats_db => "Database counters", "Счётчики базы";
    stats_tables => "Table activity", "Активность таблиц";
    stats_indexes => "Index usage", "Использование индексов";
    stats_io => "Table I/O", "Чтение таблиц";
    stats_sizes => "Table and index sizes", "Объём таблиц и индексов";
    stats_unused => "Unused indexes", "Неиспользуемые индексы";
    stats_vacuum => "Vacuum and analyze", "Очистка и анализ";
    stats_vacuum_progress => "Vacuum progress", "Ход VACUUM";
    stats_index_progress => "Index creation progress", "Создание индексов";
    stats_functions => "Function calls", "Вызовы функций";
    stats_statements => "Top statements by total time", "Запросы по суммарному времени";
    stats_replication => "Replication · server", "Репликация · сервер";
    stats_slots => "Replication slots · server", "Слоты репликации · сервер";
    stats_reports => "Reports", "Отчёты";
    stats_connections => "Connections", "Подключения";
    stats_storage => "Storage and maintenance", "Хранение и обслуживание";
    stats_workload => "Workload", "Нагрузка";
    stats_attention => "Needs attention", "Требуют внимания";
    stats_no_issues => "No long transactions, idle transactions or lock waits.", "Нет долгих транзакций, простоя в транзакции или ожидания блокировок.";
    stats_manual => "Manual", "Вручную";
    stats_interval(n) => "Every {n} s", "Каждые {n} с";
    stats_threshold(n) => "At least {n} s", "От {n} с";
    stats_wait_rate => "Rates appear after the second sample", "Скорость появится после второго замера";
    stats_transactions => "Transactions / s", "Транзакции в секунду";
    stats_cache => "Cache hit ratio", "Попадания в кеш";
    stats_commit => "Commits", "Фиксации";
    stats_rollback => "Rollbacks", "Откаты";
    stats_deadlocks => "Deadlocks", "Взаимоблокировки";
    stats_since(s) => "Counters since {s}", "Счётчики с {s}";
    stats_sql => "Open SQL in a console", "Открыть SQL в консоли";
    stats_updated(s) => "Updated {s}", "Обновлено в {s}";
    stats_monitor => "Session activity", "Активность сеансов";
    stats_duration => "Duration", "Длительность";
    stats_blocked => "Blocked", "Заблокированы";
    stats_role => "Role", "Роль";
    stats_threshold_tip => "Long transaction threshold", "Порог долгой транзакции";
    stats_refresh_tip => "Refresh overview automatically", "Автообновление обзора";
    stats_report_manual => "Manual refresh keeps rows in place as you inspect them.", "Обновляйте вручную, чтобы строки не сдвигались во время просмотра.";
    stats_overview_tip => "Go back to the statistics overview", "Вернуться к сводке";
    stats_counter_hint => "Totals since the last statistics reset", "С момента сброса статистики";
    stats_issue_hint => "Open session details", "Открыть карточку сеанса";
    stats_problem => "The latest sample failed. The previous data is still visible.", "Не удалось получить новый замер. На экране остались предыдущие данные.";

    grid_yes => "Yes", "Да";
    grid_no => "No", "Нет";
    grid_search => "Search settings", "Поиск настроек";
    grid_no_match => "No matching settings", "Настройки не найдены";
    grid_clear_search => "Clear search", "Очистить поиск";
    grid_data => "Data editor and viewer", "Редактор и просмотр данных";
    grid_layout => "Pages and layout", "Страницы и таблица";
    grid_appearance => "Grid appearance", "Вид таблицы";
    grid_values => "Value display", "Отображение значений";
    grid_formats => "Numbers, dates and time", "Числа, дата и время";
    grid_behavior => "Sorting and editing", "Сортировка и правки";
    grid_preview => "Preview", "Предпросмотр";
    grid_display_hint => "Display only. Editing, copying and exports use the original values.", "Оформление действует только на экране. При редактировании, копировании и экспорте используются исходные значения.";
    grid_restore => "Reset this section", "Сбросить раздел";
    grid_pager => "Pagination controls", "Панель пагинации";
    grid_pager_top => "Above the grid", "Над таблицей";
    grid_pager_bottom => "Below the grid", "Под таблицей";
    grid_limit_error => "Enter a page size from 1 to 10,000 rows.", "Введите размер страницы от 1 до 10 000 строк.";
    grid_font => "Grid font", "Шрифт таблицы";
    grid_font_size => "Grid font size", "Размер шрифта таблицы";
    grid_font_ui => "Interface", "Интерфейс";
    grid_font_code => "Monospace", "Моноширинный";
    grid_row_lines => "Horizontal lines", "Горизонтальные линии";
    grid_column_lines => "Vertical lines", "Вертикальные линии";
    grid_striped => "Alternate row colors", "Чередовать цвет строк";
    grid_null_label => "Display NULL as", "Отображать NULL как";
    grid_boolean_label => "Boolean values", "Логические значения";
    grid_preview_chars => "Characters in a cell preview", "Символов в ячейке";
    grid_preview_note => "The cell inspector shows the full value.", "Полное значение доступно в просмотре ячейки.";
    grid_decimal => "Decimal separator", "Десятичный разделитель";
    grid_grouping => "Thousands separator", "Разделитель разрядов";
    grid_none => "None", "Без разделителя";
    grid_space => "Space", "Пробел";
    grid_dot => "Period", "Точка";
    grid_comma => "Comma", "Запятая";
    grid_dates => "Date format", "Формат даты";
    grid_time => "Time format", "Формат времени";
    grid_zone => "Timestamp time zone", "Часовой пояс даты и времени";
    grid_zone_note => "Only affects timestamps that include a time zone. Text values stay as recorded.", "Меняет только значения даты и времени с часовым поясом. Текст остаётся как в базе.";
    grid_zone_source => "From the database", "Из базы";
    grid_zone_local => "System time zone", "Системный";
    grid_order => "Primary key order", "Порядок по первичному ключу";
    grid_order_note => "Applies to new table reads. Click a column header to override it. The SQL in consoles stays unchanged.", "Применяется при чтении таблиц. Щелчок по заголовку столбца меняет порядок. SQL в консолях остаётся прежним.";
    grid_read_only => "Open tables as read-only", "Запретить правки в таблицах";
    grid_read_only_note => "Double-click opens the cell inspector. This setting leaves database permissions unchanged.", "Двойной щелчок открывает просмотр ячейки. Права в базе данных остаются прежними.";
    grid_edit_locked => "Editing is disabled in Settings → Data editor and viewer → Sorting and editing.", "Правки отключены в разделе «Настройки → Редактор и просмотр данных → Сортировка и правки».";
    grid_unsaved => "Save or discard pending table changes before switching to read-only.", "Перед включением режима чтения запишите или отмените правки во всех таблицах.";
    grid_enter => "After pressing Enter", "После нажатия Enter";
    grid_enter_stay => "Stay on this cell", "Остаться в ячейке";
    grid_enter_next => "Edit the next cell", "Править следующую ячейку";
    grid_enter_down => "Edit the row below", "Править строку ниже";
    grid_wrap => "Tab moves to the next row after the last column", "Tab переходит на новую строку после последнего столбца";
    grid_enter_note => "Enter and Tab add edits to the review list. Only confirmation writes to the database.", "Enter и Tab добавляют правки в список. Запись в базу происходит только после подтверждения.";
    grid_move_right => "Enter — next cell · Esc — cancel", "Enter — к следующей ячейке · Esc — отмена";
    grid_move_down => "Enter — next row · Esc — cancel", "Enter — к следующей строке · Esc — отмена";
    grid_editing => "Editing", "Редактирование";
    grid_sort => "Sorting", "Сортировка";
    grid_pagination => "Pagination", "Пагинация";
    grid_numbers => "Number format", "Формат чисел";
    grid_temporal => "Date and time", "Дата и время";
    grid_theme_note => "Applies to all open connections.", "Действует для всех открытых подключений.";
    grid_gridlines => "Cell borders", "Границы ячеек";
    grid_format_sql => "SQL formatting", "Форматирование SQL";
    grid_interface => "Interface", "Интерфейс";
    style_transparency => "Transparency", "Прозрачность";
    style_panels => "Translucent panels", "Полупрозрачные панели";
    style_sql => "Translucent SQL editor", "Полупрозрачный редактор SQL";
    style_blur => "Blur behind the window", "Размывать фон за окном";
    style_intensity => "Transparency level", "Интенсивность прозрачности";
    style_low => "Subtle", "Слабая";
    style_medium => "Moderate", "Умеренная";
    style_high => "Strong", "Заметная";
    style_motion => "Interface animations", "Анимации интерфейса";
    style_motion_note => "Smooth transitions for dialogs, menus, panels, and notifications.", "Плавные переходы для окон, меню, панелей и уведомлений.";

    modify_table => "Modify table", "Изменить таблицу";
    new_schema => "Create schema", "Создать схему";
    new_database => "Create database", "Создать базу данных";
    manage_roles => "Roles and members", "Роли и участники";
    manage_privileges => "Object privileges", "Права на объект";
    new_role => "Create role", "Создать роль";
    you => "You", "Вы";
    role_without_login => "The new role groups permissions. It cannot sign in.", "Новая роль объединяет права. Войти под ней нельзя.";
    principals => "Users and roles", "Пользователи и роли";
    no_principals => "No users or roles are visible to this account.", "Этой учётной записи недоступен список пользователей и ролей.";
    principal_search => "Find a user or role", "Найти пользователя или роль";
    select_principal => "Select a user or role.", "Выберите пользователя или роль.";
    select_permission => "Select at least one privilege.", "Выберите хотя бы одно право.";
    member_of => "Direct membership", "Прямое членство в ролях";
    role_members => "Direct members", "Прямые участники";
    grant_membership => "Assign a role", "Назначить роль";
    remove_membership => "Revoke role membership", "Исключить из роли";
    membership_hint => "Choose a role to assign it. Choosing a role already held prepares a revocation.", "Выберите роль для назначения. Если она уже назначена, будет подготовлен отзыв.";
    membership_readonly => "No roles available to assign or revoke for this account.", "Для этой учётной записи нет доступных ролей для назначения или отзыва.";
    database_scope => "This server uses databases as schemas. Grant access after creation from the database menu.", "На этом сервере схема соответствует базе данных. После создания выдайте права через меню базы.";
    create_denied => "Creation privileges could not be verified. You can still copy the SQL.", "Права на создание не подтверждены. SQL можно скопировать.";
    initial_grants => "Initial privileges", "Начальные права";
    grantee => "Grant to", "Получатель прав";
    direct_grants => "Direct privileges", "Права на объект, выданные напрямую";
    grant_access => "Grant", "Выдать";
    revoke_access => "Revoke", "Отозвать";
    grant_readonly => "This account cannot delegate privileges on the object.", "Эта учётная запись не может передавать права на объект.";
    grantable_only => "Unavailable privileges are dimmed. Only direct grants can be revoked here.", "Недоступные права отмечены серым. Здесь можно отозвать права, выданные напрямую.";
    access_inherited => "Access inherited through other roles may remain.", "Доступ, полученный через другие роли, может сохраниться.";
    access_implicit_commit => "This statement commits immediately. ROLLBACK cannot undo it.", "Команда фиксируется сразу. Отменить её через ROLLBACK нельзя.";
    clear_change => "Reset selection", "Сбросить выбор";
    finish_access_edit => "Apply or reset the current change to switch accounts.", "Чтобы сменить учётную запись, примените или сбросьте изменения.";
    original_definition => "Original", "Исходное значение";
    structure_summary => "Table structure", "Структура таблицы";
    alter_hint => "Select a column or index to edit its properties. Changes appear in the SQL preview below.", "Выберите столбец или индекс для настройки. Изменения появятся в SQL внизу.";
    alter_readonly => "No permission to alter this table. You can inspect its current structure.", "Нет прав на изменение этой таблицы. Можно просмотреть текущую структуру.";
    sqlite_alter => "Changing an existing column’s type, default or nullability may require rebuilding the SQLite table.", "Для изменения типа, значения по умолчанию или допустимости NULL может потребоваться пересоздание таблицы SQLite.";
    alter_locked => "Some properties are protected by dependencies, privileges or database restrictions.", "Часть свойств защищена зависимостями, правами или ограничениями СУБД.";
    replace_index => "To change the definition, remove this index and add a new one.", "Чтобы изменить определение, удалите индекс и добавьте новый.";
    default_examples => "Examples include 0, 'active', NULL and CURRENT_TIMESTAMP.", "Можно указать 0, 'active', NULL или CURRENT_TIMESTAMP.";
    undo_drop => "Undo last removal", "Отменить последнее удаление";
    admin_loading => "Reading the current definition and privileges…", "Загружаем структуру и права…";
    admin_checking => "Checking the change…", "Проверяем изменение…";
    admin_review => "Review changes", "Проверка изменений";
    admin_apply => "Apply changes", "Применить изменения";
    admin_applying => "Applying changes…", "Применяем изменения…";
    admin_wait => "Wait for the database to finish applying the changes.", "Дождитесь завершения операции в базе данных.";
    admin_pending => "Finish editing rows and wait for queries on this table to complete first.", "Сначала завершите правку строк и дождитесь выполнения запросов этой таблицы.";
    admin_unsaved => "The pending structure or access change will be lost.", "Несохранённые изменения структуры или прав будут потеряны.";
    admin_discard => "Discard changes?", "Отменить изменения?";
    admin_uncertain => "The server did not confirm the change. Check the catalog before retrying.", "Сервер не подтвердил изменение. Перед повтором сверьтесь с каталогом.";
    admin_approved => "I understand the consequences", "Я понимаю последствия";
    review_changed => "The change no longer matches the preview. Review the SQL again.", "Изменения не совпадают с предпросмотром. Проверьте SQL ещё раз.";
    before_change => "Before", "Было";
    after_change => "After", "Станет";
    no_change => "No changes yet", "Изменений пока нет";
    admin_success(name) => "Updated {name}", "Обновлено · {name}";
    schema_created(name) => "Created {name}", "Создано · {name}";
    access_updated => "Access changes applied", "Изменения прав применены";
}
