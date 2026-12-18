use crate::i18n::Language;

macro_rules! messages {
    ($($name:ident => $en:literal, $ru:literal;)*) => {$(
        pub(in crate::db) fn $name() -> &'static str {
            match Language::current() {
                Language::En => $en,
                Language::Ru => $ru,
            }
        }
    )*};
}

messages! {
    unsupported => "Select an ordinary user table in a supported schema.",
        "Выберите обычную пользовательскую таблицу в поддерживаемой схеме.";
    denied => "Check write access and permission to alter this table.",
        "Проверьте доступ на запись и права на изменение этой таблицы.";
    mysql_denied => "Check ALTER, CREATE and INSERT privileges. Renaming also requires DROP, and indexes may require INDEX.",
        "Проверьте права ALTER, CREATE и INSERT. Для переименования нужно также DROP, для индексов может потребоваться INDEX.";
    stale => "The target or table definition changed. Reopen the editor before applying changes.",
        "База или структура таблицы изменилась. Откройте редактор заново перед применением изменений.";
    empty => "There are no changes to apply.", "Нет изменений для применения.";
    locked => "This editor cannot change the selected column, key or index.",
        "Редактор не поддерживает это изменение столбца, ключа или индекса.";
    duplicate => "The name is already in use. Choose a different name.",
        "Это имя уже занято. Выберите другое.";
    reorder => "Keep existing columns in their original order and append new ones.",
        "Сохраните порядок исходных столбцов и добавляйте новые в конец.";
    one_column => "Keep at least one column.", "Оставьте хотя бы один столбец.";
    dependent_index => "Drop the referencing index before removing this column.",
        "Сначала удалите индекс, в котором используется этот столбец.";
    index_columns => "Choose one or more distinct columns from the edited table.",
        "Выберите один или несколько разных столбцов из изменённой таблицы.";
    invalid_default => "Use a number, a single-quoted string, TRUE, FALSE, NULL or a supported CURRENT_TIMESTAMP value.",
        "Укажите число, строку в одинарных кавычках, TRUE, FALSE, NULL или CURRENT_TIMESTAMP, если СУБД его поддерживает.";
    null_default => "A NOT NULL column cannot have a NULL default.",
        "Для столбца NOT NULL нельзя задать значение NULL по умолчанию.";
    sqlite_default => "SQLite requires a non-NULL constant default when adding a NOT NULL column.",
        "При добавлении столбца NOT NULL в SQLite нужно постоянное значение по умолчанию, отличное от NULL.";
    pg_type => "Enter a built-in PostgreSQL type and optional size.",
        "Укажите встроенный тип PostgreSQL и при необходимости размер.";
    mysql_lock => "Another edit is in progress. Refresh the table and try again.",
        "Таблица уже изменяется. Обновите её и повторите попытку.";
    implicit => "The server commits this single ALTER TABLE implicitly. It cannot be rolled back. Avoid concurrent schema changes outside DB Hero.",
        "Сервер автоматически фиксирует единственную команду ALTER TABLE. Отмена невозможна. Исключите одновременные изменения схемы вне DB Hero.";
    locks => "Schema changes can lock the table and block other sessions.",
        "Изменение структуры может заблокировать таблицу и задержать другие сеансы.";
    dependencies => "Check dependent views, triggers, keys and application queries before applying.",
        "Перед применением проверьте зависимые представления, триггеры, ключи и запросы приложений.";
    affected => "Related objects", "Связанные объекты";
    loss => "Dropping these columns permanently deletes their values",
        "При удалении столбцов их значения будут безвозвратно потеряны";
    conversion => "Type conversion may rewrite the table, lose precision or fail",
        "Преобразование типа может переписать таблицу, привести к потере точности или завершиться ошибкой";
    required => "Check existing rows for NULL values before enforcing NOT NULL.",
        "Перед включением NOT NULL проверьте значения NULL в существующих строках.";
    no_default => "Adding NOT NULL without a default can fail on a populated table or fill rows with implicit values.",
        "Добавление NOT NULL без значения по умолчанию может завершиться ошибкой или заполнить существующие строки неявными значениями.";
    drop_index => "Dropping indexes may slow down queries and remove uniqueness guarantees",
        "Удаление индексов может замедлить запросы и отменить проверку уникальности";
    unique => "A unique index requires distinct values in existing rows.",
        "Для уникального индекса значения в существующих строках должны быть уникальны.";
}
