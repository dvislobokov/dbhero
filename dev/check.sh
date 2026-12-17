#!/bin/sh
set -eu
cd "$(dirname "$0")"
DBHERO_PASSWORD=$(sed -n 's/^DBHERO_PASSWORD=//p' .env)
: "${DBHERO_PASSWORD:?}"
export DBHERO_PASSWORD

docker compose exec -T postgres sh -c 'PGPASSWORD="$READER_PASSWORD" psql -h postgres -U dbhero -d shop -c "SELECT current_user, count(*) FROM customers"'
docker compose exec -T mysql sh -c 'MYSQL_PWD="$MYSQL_PASSWORD" mysql -h mysql -u dbhero shop -e "SELECT current_user()"'
docker compose exec -T maria sh -c 'MYSQL_PWD="$MARIADB_PASSWORD" mariadb -h maria -u dbhero shop -e "SELECT current_user()"'
docker compose exec -T mongo mongosh --quiet --eval '
    db.getSiblingDB("admin").auth("dbhero", process.env.DBHERO_PASSWORD);
    print("MongoDB shop collections: " + db.getSiblingDB("shop").getCollectionNames().length)'
docker compose exec -T redis sh -c 'REDISCLI_AUTH="$REDIS_PASSWORD" redis-cli --user dbhero ping' | grep -x PONG
docker compose exec -T -e DBHERO_PASSWORD ignite bash -c '
    "$IGNITE_HOME/bin/sqlline.sh" -u jdbc:ignite:thin://127.0.0.1:10800 -n dbhero -p "$DBHERO_PASSWORD" -e "SELECT 1" 2>&1
' | grep "1 row selected"
docker compose --profile sqlserver exec -T -e DBHERO_PASSWORD mssql sh -c '
    SQLCMDPASSWORD="$DBHERO_PASSWORD" /opt/mssql-tools18/bin/sqlcmd -S localhost -U dbhero -d shop -C -b -W -Q "SELECT current_user, DB_NAME()"'
