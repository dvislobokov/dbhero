#!/usr/bin/env bash
# Isolated databases for the ignored driver tests. Does not read dev/.env or use the shared lab.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "${ACCEPT_EULA:-N}" != Y ]]; then
    echo "Set ACCEPT_EULA=Y only if you accept the SQL Server 2022 Developer license." >&2
    exit 2
fi
export DBHERO_TEST_HOST=127.0.0.1 DBHERO_TDS_HOST=127.0.0.1 DBHERO_TEST_DB=dbhero_test
DBHERO_PASSWORD="DbH1!$(openssl rand -hex 16)"
admin="QaA2!$(openssl rand -hex 20)"
export DBHERO_PASSWORD DBHERO_TEST_WRITES=dbhero_test
if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
    echo "::add-mask::$DBHERO_PASSWORD"
    echo "::add-mask::$admin"
fi
declare -a ids=()
cleanup() {
    for id in "${ids[@]}"; do docker rm -fv "$id" >/dev/null || true; done
}
trap cleanup EXIT
start() {
    local id
    id=$(docker run -d "$@")
    ids+=("$id")
}
start -p 127.0.0.1::5432 -e POSTGRES_PASSWORD="$admin" -e POSTGRES_DB=dbhero_test postgres:16-alpine
start -p 127.0.0.1::3306 -e MARIADB_DATABASE=dbhero_test -e MARIADB_ROOT_PASSWORD="$admin" mariadb:11.4
start -p 127.0.0.1::3306 -e MYSQL_DATABASE=dbhero_test -e MYSQL_ROOT_PASSWORD="$admin" mysql:8.4
start -p 127.0.0.1::1433 -e MSSQL_PID=Developer -e ACCEPT_EULA=Y -e MSSQL_SA_PASSWORD="$admin" mcr.microsoft.com/mssql/server:2022-latest
port() { docker port "$1" "$2/tcp" | sed -n 's/^127\.0\.0\.1://p'; }
DBHERO_PG_PORT=$(port "${ids[0]}" 5432)
DBHERO_MARIA_PORT=$(port "${ids[1]}" 3306)
DBHERO_MYSQL_PORT=$(port "${ids[2]}" 3306)
DBHERO_TDS_PORT=$(port "${ids[3]}" 1433)
export DBHERO_PG_PORT DBHERO_MARIA_PORT DBHERO_MYSQL_PORT DBHERO_TDS_PORT
pg() { docker exec -i -e PGPASSWORD="$admin" "${ids[0]}" psql -h 127.0.0.1 -U postgres -v ON_ERROR_STOP=1 -d dbhero_test; }
maria() { docker exec -i -e MYSQL_PWD="$admin" "${ids[1]}" mariadb --default-character-set=utf8mb4 --protocol=TCP -u root dbhero_test; }
my() { docker exec -i -e MYSQL_PWD="$admin" "${ids[2]}" mysql --default-character-set=utf8mb4 --protocol=TCP -u root dbhero_test; }
ms() { docker exec -i -e SQLCMDPASSWORD="$admin" "${ids[3]}" /opt/mssql-tools18/bin/sqlcmd -S localhost -U sa -C -b; }
for db in pg maria my ms; do
    echo "Waiting for $db"
    for attempt in {1..90}; do
        if "$db" <<<"SELECT 1;" >/dev/null 2>&1; then break; fi
        if [[ $attempt == 90 ]]; then echo "$db timed out" >&2; exit 1; fi
        sleep 2
    done
done
pg <<<"CREATE ROLE dbhero LOGIN PASSWORD '$DBHERO_PASSWORD';"
pg <dev/fixtures/postgres.sql
for db in maria my; do
    "$db" <dev/fixtures/mysql.sql
    "$db" <<SQL
CREATE USER 'dbhero'@'%' IDENTIFIED BY '$DBHERO_PASSWORD';
GRANT SELECT, SHOW VIEW, EXECUTE, CREATE, REFERENCES, INDEX ON dbhero_test.* TO 'dbhero'@'%';
GRANT INSERT, UPDATE, DELETE ON dbhero_test.qa_edits TO 'dbhero'@'%';
GRANT INSERT, UPDATE, DELETE ON dbhero_test.qa_documents TO 'dbhero'@'%';
GRANT INSERT, UPDATE, DELETE ON dbhero_test.qa_keyless TO 'dbhero'@'%';
GRANT INSERT, UPDATE, DELETE ON dbhero_test.qa_duplicates TO 'dbhero'@'%';
SQL
done
ms <<SQL
CREATE DATABASE dbhero_test;
GO
CREATE LOGIN dbhero WITH PASSWORD='$DBHERO_PASSWORD', DEFAULT_DATABASE=dbhero_test;
GO
SQL
{ echo 'USE dbhero_test;'; echo 'GO'; cat dev/fixtures/mssql.sql; } | ms

source dev/live-tests.sh
# Allow a local run to reuse prebuilt engine and application test binaries.
if [[ $# -ge 1 ]]; then engine_runner=("$1"); fi
if [[ $# -ge 2 ]]; then app_runner=("$2"); fi
run_live_tests engine lab:: create:: edit::tests::server_transactions \
    diagram::tests::postgres_diagram server::diagram::tests::
run_live_tests app engine_tests::mssql_console engine_tests::postgres_run_shortcut \
    engine_tests::pg_scopes_autocomplete

# Keep the ordinary driver tests on their original restricted accounts.
run_live_tests engine server::access::mysql::tests::restricted_
for db in maria my; do
    "$db" <<'SQL'
GRANT ALTER, DROP, INSERT ON dbhero_test.* TO 'dbhero'@'%';
SQL
done
run_live_tests engine alter::server_tests::

# Access management uses only the four temporary containers above. Never use
# these grants to initialize a shared development account.
pg <<'SQL'
ALTER ROLE dbhero CREATEROLE;
CREATE ROLE qa_access_user LOGIN;
GRANT CREATE ON DATABASE dbhero_test TO dbhero;
GRANT SELECT ON TABLE public.customers, public.customer_names TO dbhero WITH GRANT OPTION;
SQL
ms <<'SQL'
USE dbhero_test;
GO
GRANT CREATE ROLE, CREATE SCHEMA TO dbhero;
CREATE USER qa_access_user WITHOUT LOGIN;
GRANT SELECT ON OBJECT::dbo.customers TO dbhero WITH GRANT OPTION;
GRANT SELECT ON OBJECT::dbo.customer_names TO dbhero WITH GRANT OPTION;
GO
SQL
for db in maria my; do
    "$db" <<'SQL'
REVOKE SELECT, SHOW VIEW, EXECUTE, CREATE, REFERENCES, INDEX, ALTER, DROP, INSERT ON dbhero_test.* FROM 'dbhero'@'%';
GRANT CREATE, DROP ON *.* TO 'dbhero'@'%';
GRANT SELECT, SHOW VIEW ON `dbhero\_test`.* TO 'dbhero'@'%' WITH GRANT OPTION;
GRANT SELECT (Host,User,Db,Select_priv,Insert_priv,Update_priv,Delete_priv,References_priv,Trigger_priv,Create_priv,Alter_priv,Index_priv,Show_view_priv,Execute_priv,Grant_priv) ON mysql.db TO 'dbhero'@'%';
GRANT SELECT (Host,User,Db,Table_name,Table_priv,Column_priv) ON mysql.tables_priv TO 'dbhero'@'%';
SQL
done
my <<'SQL'
GRANT SELECT (Host,User,account_locked) ON mysql.user TO 'dbhero'@'%';
GRANT SELECT ON mysql.role_edges TO 'dbhero'@'%';
GRANT CREATE ROLE, DROP ROLE, ROLE_ADMIN ON *.* TO 'dbhero'@'%';
SQL
maria <<'SQL'
GRANT SELECT (Host,User,is_role) ON mysql.user TO 'dbhero'@'%';
GRANT SELECT ON mysql.roles_mapping TO 'dbhero'@'%';
GRANT CREATE USER ON *.* TO 'dbhero'@'%';
SQL
run_live_tests engine access::server_tests:: server::access::mysql::tests::manage_

# These grants and revocations apply only to the throwaway PostgreSQL container.
pg <<<"GRANT pg_read_all_stats TO dbhero;"
run_live_tests engine stats::tests::privileged_monitoring
pg <<'SQL'
REVOKE pg_read_all_stats FROM dbhero;
REVOKE SELECT ON pg_catalog.pg_stat_activity, pg_catalog.pg_stat_database, pg_catalog.pg_database FROM PUBLIC;
SQL
run_live_tests engine stats::tests::restricted_catalog_still_opens
pg <<<"REVOKE SELECT ON pg_catalog.pg_class, pg_catalog.pg_namespace FROM PUBLIC;"
run_live_tests app engine_tests::restricted_object_catalog
