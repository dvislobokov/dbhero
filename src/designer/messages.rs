use dbhero_core::i18n::Language;

macro_rules! captions {
    ($($name:ident => $en:literal, $ru:literal;)*) => {
        $(pub(crate) fn $name() -> &'static str {
            match Language::current() {
                Language::En => $en,
                Language::Ru => $ru,
            }
        })*
    }
}

captions! {
    create => "Create table…", "Создать таблицу…";
    title => "Create table", "Создание таблицы";
    table => "Table", "Таблица";
    columns => "Columns", "Столбцы";
    keys => "Keys", "Ключи";
    foreign_keys => "Foreign keys", "Внешние ключи";
    indexes => "Indexes", "Индексы";
    checks => "Check constraints", "Ограничения CHECK";
    grants => "Grants", "Права";
    column => "Column", "Столбец";
    key => "Key", "Ключ";
    foreign_key => "Foreign key", "Внешний ключ";
    index => "Index", "Индекс";
    constraint => "Check", "Ограничение";
    grant => "Grant", "Права для роли";
    name => "Name", "Имя";
    comment => "Comment", "Комментарий";
    persistence => "Persistence", "Тип таблицы";
    persistent => "Persistent (LOGGED)", "Постоянная (LOGGED)";
    unlogged => "Unlogged", "Без журнала (UNLOGGED)";
    strict_hint => "STRICT allows INT, INTEGER, REAL, TEXT, BLOB and ANY.", "В режиме STRICT доступны INT, INTEGER, REAL, TEXT, BLOB и ANY.";
    rowid_hint => "WITHOUT ROWID requires a primary key. Supply all key values when inserting rows.", "Для WITHOUT ROWID нужен первичный ключ. При вставке указывайте все его значения.";
    rowid_exclusive => "Turn off AUTOINCREMENT on the primary key before choosing WITHOUT ROWID.", "Чтобы включить WITHOUT ROWID, снимите AUTOINCREMENT у первичного ключа.";
    sqlite_memory => "This demo database lives in memory. Its tables disappear when you disconnect.", "Демобаза хранится в памяти. После отключения таблицы исчезнут.";
    sqlite_auto => "AUTOINCREMENT works only with a single INTEGER PRIMARY KEY. SQLite assigns IDs automatically even without it.", "AUTOINCREMENT доступен только для одного столбца INTEGER PRIMARY KEY. SQLite сам назначает ID и без этой опции.";
    sqlite_read_only => "This database is read-only. You can design the table and copy the SQL.", "База открыта только для чтения. Можно собрать таблицу и скопировать SQL.";
    ms_no_create => "The current login needs CREATE TABLE and ALTER on this schema. You can copy the SQL.", "Для создания нужны CREATE TABLE в базе и ALTER в схеме. Можно скопировать SQL.";
    mysql_ddl => "The server checks privileges when it runs the single CREATE TABLE statement. DDL cannot be rolled back.", "Сервер проверит права при выполнении одной команды CREATE TABLE. Изменение нельзя отменить через ROLLBACK.";
    mysql_engine => "InnoDB stores the indexes and foreign keys defined in CREATE TABLE.", "Таблица InnoDB создаётся вместе с индексами и внешними ключами.";
    mysql_identity => "Use an integer column that comes first in a key or index.", "Выберите целочисленный столбец, который стоит первым в ключе или индексе.";
    mysql_target => "Target database", "База данных";
    mysql_required => "Select target columns in the same order as the local columns.", "Выберите целевые столбцы в порядке локальных столбцов.";
    mysql_ref_failed => "Could not load target columns. Check access to the table.", "Не удалось получить целевые столбцы. Проверьте права на таблицу.";
    unlogged_warning => "Unlogged tables are truncated after a crash and are not replicated to standby servers.", "После аварии PostgreSQL очищает такие таблицы. Их содержимое не попадает на резервные серверы.";
    partition => "Partitioning", "Секционирование";
    partition_key => "Partition key", "Ключ секции";
    partition_tip => "Enter columns or expressions separated by commas. Create the partitions separately before inserting data.", "Укажите столбцы или выражения через запятую. Перед вставкой данных создайте сами секции отдельно.";
    options => "Storage options", "Параметры хранения";
    table_access => "Access method", "Метод доступа";
    tablespace => "Tablespace", "Табличное пространство";
    owner => "Owner", "Владелец";
    current_user => "Current role", "Текущая роль";
    server_default => "Server default", "По умолчанию";
    optional => "Optional", "Необязательно";
    none => "None", "Нет";
    type_name => "Data type", "Тип данных";
    catalog => "Catalog", "Каталог";
    search => "Search…", "Найти…";
    new_column => "Add column", "Добавить столбец";
    quick_id => "Add id and primary key", "Добавить id и первичный ключ";
    not_null => "Required (NOT NULL)", "Обязательное значение (NOT NULL)";
    value => "Value", "Значение";
    default_value => "Default SQL", "DEFAULT";
    identity => "Identity", "Идентификатор";
    source => "Column kind", "Вид столбца";
    ordinary => "Regular", "Обычный";
    computed => "Computed (PERSISTED)", "Вычисляемый (PERSISTED)";
    generated => "Generated (STORED)", "Вычисляемый (STORED)";
    expression => "Expression", "Выражение";
    expression_required => "Enter an expression for the computed column.", "Введите выражение для вычисляемого столбца.";
    expression_hint => "SQL expression", "SQL-выражение";
    primary_key => "Primary key", "Первичный ключ";
    unique_key => "Unique", "Уникальный ключ";
    key_type => "Key type", "Тип ключа";
    defer => "Deferrable", "Отложенная проверка (DEFERRABLE)";
    defer_initial => "Initially deferred", "Отложить до конца транзакции";
    index_method => "Index method", "Метод индекса";
    include => "Included columns", "INCLUDE";
    predicate => "Predicate (WHERE)", "Условие (WHERE)";
    unique => "Unique index", "Уникальный индекс";
    no_columns => "Add a column with a name first.", "Сначала добавьте столбец и укажите имя.";
    member_tip => "Select columns in key order. Click a selected name to remove it.", "Добавляйте столбцы в порядке ключа. Нажмите на выбранное имя, чтобы его убрать.";
    reference => "Reference", "Ссылка";
    ref_schema => "Target schema", "Схема";
    ref_table => "Target table", "Таблица";
    ref_columns => "Target columns", "Столбцы ссылки";
    ref_default => "Leave empty to reference the primary key. Otherwise match the local column order.", "Если ничего не выбрано, используется первичный ключ. Иначе соблюдайте порядок локальных столбцов.";
    ref_pending => "Loading target columns…", "Загружаем столбцы…";
    ref_failed => "Could not load target columns. Leave the selection empty to reference the primary key.", "Не удалось загрузить столбцы. Для ссылки на первичный ключ оставьте выбор пустым.";
    choose => "Choose…", "Выбрать…";
    role => "Role", "Роль";
    permissions => "Privileges", "Привилегии";
    grant_option => "Allow this role to grant the selected privileges", "Разрешить роли передавать эти права";
    public_hint => "PUBLIC grants these privileges to every role.", "Если указать PUBLIC, права получат все роли.";
    add => "Add", "Добавить";
    remove => "Remove", "Удалить";
    up => "Move up", "Переместить вверх";
    down => "Move down", "Переместить вниз";
    in_use => "Remove this column from keys and indexes first.", "Сначала уберите столбец из ключей и индексов.";
    preview => "SQL preview", "Предпросмотр SQL";
    draft => "Draft", "Черновик";
    preview_empty => "Add columns to complete this table.", "Добавьте столбцы.";
    preview_name => "Enter a table name.", "Укажите имя таблицы.";
    preview_error => "Fix the issue below to generate the SQL.", "Исправьте ошибку внизу, чтобы получить SQL.";
    copy => "Copy SQL", "Копировать SQL";
    copied => "SQL copied", "SQL скопирован";
    review => "Review SQL", "Проверить SQL";
    confirm_title => "Review before creating", "Проверка перед созданием";
    confirm_expl => "The following statements will run together in a single transaction.", "Эти команды будут выполнены в одной транзакции.";
    confirm => "Create table", "Создать таблицу";
    cancel => "Cancel", "Отмена";
    back => "Back to editing", "К редактированию";
    close => "Close", "Закрыть";
    loading => "Loading table options…", "Загружаем параметры таблицы…";
    retry => "Retry", "Повторить";
    no_create => "The current role lacks CREATE on this schema. You can design the table and copy the SQL.", "У роли нет права CREATE в этой схеме. Можно собрать таблицу и скопировать SQL.";
    wait => "Wait for the database to finish creating the table.", "Дождитесь завершения создания таблицы.";
    applying => "Creating table…", "Создаём таблицу…";
    unconfirmed => "Creation could not be confirmed. Refresh the catalog and check whether the table exists before trying again.", "Создание таблицы не подтверждено. Обновите каталог и проверьте наличие таблицы перед повтором.";
    discard_title => "Discard the table draft?", "Отменить создание таблицы?";
    discard => "Discard draft", "Удалить черновик";
    unsaved => "The table draft will be lost.", "Черновик таблицы будет потерян.";
    keep => "Keep editing", "Продолжить работу";
    new_name => "New table", "Новая таблица";
    ready => "Ready for review", "Можно проверить SQL";
    change_blocked => "The draft changed. Review the new SQL before creating the table.", "Черновик изменился. Повторно проверьте SQL перед созданием.";
    select_ref => "Choose a target table to select columns.", "Выберите таблицу, чтобы указать столбцы.";
    exclusive => "Use one of DEFAULT, IDENTITY or a generated expression.", "Выберите что-то одно из DEFAULT, IDENTITY или вычисляемого выражения.";
    pk_column => "Part of the primary key", "Входит в первичный ключ";
    add_selected => "Add a column…", "Добавить столбец…";
    add_privilege => "Add a privilege…", "Добавить право…";
    type_search => "Find a data type", "Найти тип данных";
    confirm_warning => "Check the new owner and grants before applying.", "Проверьте владельца и выдаваемые права перед созданием.";
    expression_warning => "The database will evaluate the SQL expressions you enter.", "СУБД будет выполнять введённые SQL-выражения.";
    table_section => "Properties", "Свойства";
    storage_section => "Storage", "Хранение";
    name_automatic => "Automatic name", "Автоматическое имя";
}

pub(crate) fn created(name: &str) -> String {
    match Language::current() {
        Language::En => format!("Created table {name}"),
        Language::Ru => format!("Создана таблица {name}"),
    }
}
