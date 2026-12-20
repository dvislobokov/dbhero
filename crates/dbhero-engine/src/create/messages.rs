use dbhero_core::i18n::Language;

macro_rules! messages {
    ($($key:ident $(($($arg:ident),+))? => $en:literal, $ru:literal;)*) => {
        $(messages!(@define $key $(($($arg),+))? => $en, $ru);)*
    };
    (@define $key:ident => $en:literal, $ru:literal) => {
        pub(super) fn $key() -> &'static str {
            match Language::current() {
                Language::En => $en,
                Language::Ru => $ru,
            }
        }
    };
    (@define $key:ident ($($arg:ident),+) => $en:literal, $ru:literal) => {
        pub(super) fn $key($($arg: impl std::fmt::Display),+) -> String {
            match Language::current() {
                Language::En => format!($en, $($arg=$arg),+),
                Language::Ru => format!($ru, $($arg=$arg),+),
            }
        }
    };
}

messages! {
    commit => "The server did not confirm the commit. Refresh the schema before retrying.", "Сервер не подтвердил запись. Перед повтором обновите схему.";
    no_create(schema) => "No CREATE privilege on schema “{schema}”.", "Нет права CREATE в схеме «{schema}».";
    denied => "Insufficient privileges to apply the table definition.", "Не хватает прав для создания таблицы с этими параметрами.";
    name => "Enter a name.", "Укажите имя.";
    bad_name => "PostgreSQL names must fit in 63 bytes and contain no control characters.", "Имена в PostgreSQL должны занимать до 63 байт и не содержать управляющих символов.";
    comment => "Comments cannot contain a zero byte.", "Комментарий не может содержать нулевой байт.";
    missing_column => "Add at least one column.", "Добавьте хотя бы один столбец.";
    column(n) => "Column {n}", "Столбец {n}";
    duplicate_column(name) => "Column “{name}” already exists in this design.", "Столбец «{name}» уже есть в таблице.";
    duplicate_name(name) => "The name “{name}” is already used.", "Имя «{name}» уже занято.";
    unknown_column(name) => "Column “{name}” is missing from this table.", "В таблице нет столбца «{name}».";
    repeated_column(name) => "Column “{name}” is listed twice.", "Столбец «{name}» указан дважды.";
    type_name => "Enter one PostgreSQL data type without constraints or a default.", "Укажите один тип PostgreSQL без ограничений и значения по умолчанию.";
    type_conflict => "Choose only one of default, identity or generated expression.", "Оставьте только одно свойство из трёх — значение по умолчанию, identity или выражение.";
    identity => "Identity requires smallint, integer or bigint and ALWAYS or BY DEFAULT.", "Для identity нужен тип smallint, integer или bigint и режим ALWAYS или BY DEFAULT.";
    expression => "Enter one scalar SQL expression without queries, comments or commands.", "Введите одно SQL-выражение без запросов, комментариев и команд.";
    function(name) => "Function “{name}” is not supported by the table designer.", "Конструктор таблиц не поддерживает функцию «{name}».";
    partition => "Choose RANGE, LIST or HASH and provide a partition key.", "Выберите RANGE, LIST или HASH и задайте ключ секционирования.";
    partition_list => "LIST requires exactly one partition column or expression.", "Для LIST нужен один столбец или одно выражение.";
    partition_storage => "Set storage options and the access method on individual partitions.", "Укажите параметры хранения и метод доступа на самих секциях.";
    partition_generated => "Generated columns cannot be part of a partition key.", "Вычисляемые столбцы нельзя включать в ключ секционирования.";
    partition_unique => "A unique key must include every partition column. Expressions in the partition key prevent uniqueness.", "В уникальный ключ должны входить все столбцы секционирования. С выражениями в ключе секционирования уникальность недоступна.";
    storage => "Use comma-separated name=value storage options, for example fillfactor=80.", "Укажите параметры хранения через запятую в виде имя=значение, например fillfactor=80.";
    key(n) => "Key {n}", "Ключ {n}";
    one_pk => "A table can have only one primary key.", "У таблицы может быть только один первичный ключ.";
    deferred => "Enable DEFERRABLE before choosing INITIALLY DEFERRED.", "Включите DEFERRABLE перед выбором INITIALLY DEFERRED.";
    list => "Select at least one column.", "Выберите хотя бы один столбец.";
    foreign(n) => "Foreign key {n}", "Внешний ключ {n}";
    foreign_action => "Choose NO ACTION, RESTRICT, CASCADE, SET NULL or SET DEFAULT.", "Выберите NO ACTION, RESTRICT, CASCADE, SET NULL или SET DEFAULT.";
    foreign_arity => "The source and target need the same number of columns.", "Количество исходных и целевых столбцов должно совпадать.";
    index(n) => "Index {n}", "Индекс {n}";
    check(n) => "Check {n}", "Проверка {n}";
    grant(n) => "Grant {n}", "Разрешение {n}";
    privilege => "Select distinct table privileges or ALL by itself.", "Выберите права на таблицу без повторов или только ALL.";
    public_option => "PUBLIC cannot receive WITH GRANT OPTION.", "Для PUBLIC нельзя использовать WITH GRANT OPTION.";

    unsupported(dialect,option) => "The {dialect} designer does not support “{option}”.", "Конструктор {dialect} не поддерживает параметр «{option}».";
    portable_name(dialect) => "Check the name and its length for {dialect}.", "Проверьте имя и его длину для {dialect}.";
    portable_type(dialect) => "Enter a {dialect} column type and size without constraints.", "Укажите тип столбца {dialect} и размер без ограничений.";
    strict_type => "STRICT accepts INT, INTEGER, TEXT, REAL, BLOB or ANY.", "В строгом режиме допустимы INT, INTEGER, TEXT, REAL, BLOB или ANY.";
    without_primary => "WITHOUT ROWID requires a primary key.", "Для WITHOUT ROWID нужен первичный ключ.";
    one_identity => "Only one column can use automatic numbering.", "Автонумерация доступна только для одного столбца.";
    sqlite_identity => "AUTOINCREMENT needs a single-column INTEGER primary key and a rowid table.", "AUTOINCREMENT требует первичный ключ из одного столбца INTEGER и таблицу с rowid.";
    ms_identity => "IDENTITY requires an integer or a decimal type with zero scale.", "Для IDENTITY нужен целочисленный тип или десятичное число с нулевой шкалой.";
    my_identity => "AUTO_INCREMENT requires an integer column at the start of a key or index.", "AUTO_INCREMENT требует целочисленный столбец в начале ключа или индекса.";
    generated_type => "Leave the type empty for a computed column in SQL Server.", "Для вычисляемого столбца SQL Server оставьте тип пустым.";
    generated_key => "Generated columns cannot be in the primary key.", "Вычисляемые столбцы нельзя включать в первичный ключ.";
    ordinary_column => "Add at least one regular column.", "Добавьте хотя бы один обычный столбец.";
    sqlite_ref => "A SQLite foreign key must refer to the same database.", "Внешний ключ SQLite должен ссылаться на ту же базу.";
    ref_explicit => "Specify the referenced columns.", "Укажите столбцы целевой таблицы.";
    mysql_literal => "Use single quotes and double apostrophes. Backslashes are ambiguous across SQL modes.", "Используйте одинарные кавычки и удваивайте апострофы. Обратная косая черта зависит от режима SQL.";
    mysql_comment(n) => "The comment cannot exceed {n} characters.", "Длина комментария не должна превышать {n} символов.";
    auto_name => "The table name cannot start with a temporary or system prefix.", "Имя таблицы не должно начинаться с системного или временного префикса.";
}
