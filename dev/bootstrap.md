# Первичная настройка пустых томов

До завершения настройки оставьте `LAB_BIND=127.0.0.1`. Эти инструкции нужны только для новых томов. Выполняйте команды в каталоге Compose на сервере. Вместо `<DBHERO_PASSWORD>` в SQL ниже подставьте значение из серверного файла `.env`.

## SQL Server Developer

После запуска с профилем `sqlserver` откройте SQL-консоль с административной учётной записью.

```sh
docker compose --profile sqlserver exec mssql sh -c 'SQLCMDPASSWORD="$MSSQL_SA_PASSWORD" /opt/mssql-tools18/bin/sqlcmd -S localhost -U sa -C -b'
```

Создайте тестовую базу и логин. Исключение из политики сложности пароля действует только для тестового логина.

```sql
CREATE DATABASE shop
GO
CREATE LOGIN dbhero WITH PASSWORD='<DBHERO_PASSWORD>', CHECK_POLICY=OFF, DEFAULT_DATABASE=shop
GO
USE shop
GO
CREATE USER dbhero FOR LOGIN dbhero
ALTER ROLE db_datareader ADD MEMBER dbhero
GO
```

## Apache Ignite

Активируйте новый кластер и откройте SQLLine.

```sh
docker compose exec ignite bash -c '"$IGNITE_HOME/bin/control.sh" --user ignite --password ignite --set-state ACTIVE --yes'
docker compose exec ignite bash -c '"$IGNITE_HOME/bin/sqlline.sh" -u jdbc:ignite:thin://127.0.0.1:10800 -n ignite -p ignite'
```

Подставьте вместо `<IGNITE_ADMIN>` уникальный пароль из серверного файла `.env` перед выполнением SQL.

```sql
CREATE USER "dbhero" WITH PASSWORD '<DBHERO_PASSWORD>';
ALTER USER "ignite" WITH PASSWORD '<IGNITE_ADMIN>';
```

После проверки через `./check.sh` можно вернуть адрес стенда в `LAB_BIND` и выполнить `docker compose --profile sqlserver up -d`.
