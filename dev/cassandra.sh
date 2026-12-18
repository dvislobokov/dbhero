#!/usr/bin/env bash
# Entrypoint for the optional, loopback-only Cassandra lab.
set -euo pipefail
sed -i 's/^authenticator:.*/authenticator: PasswordAuthenticator/
        s/^authorizer:.*/authorizer: CassandraAuthorizer/' "$CASSANDRA_CONF/cassandra.yaml"
if [[ ! -e /var/lib/cassandra/.dbhero-seeded ]]; then
    (
        cql() { cqlsh -u cassandra -p cassandra "$@"; }
        for attempt in {1..120}; do
            if cql -e 'SELECT release_version FROM system.local' >/dev/null 2>&1; then break; fi
            if (( attempt == 120 )); then echo 'Cassandra initialization timed out' >&2; exit 1; fi
            sleep 2
        done
        password=$(printf '%s' "$DBHERO_PASSWORD" | sed "s/'/''/g")
        cql <<CQL
CREATE KEYSPACE IF NOT EXISTS shop WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1};
CREATE ROLE IF NOT EXISTS dbhero WITH PASSWORD = '$password' AND LOGIN = true;
GRANT ALL PERMISSIONS ON KEYSPACE shop TO dbhero;
CREATE TABLE IF NOT EXISTS shop.events (
    shop_id int, seq int, label text, tags set<text>, PRIMARY KEY(shop_id,seq)
) WITH CLUSTERING ORDER BY (seq DESC);
INSERT INTO shop.events (shop_id,seq,label,tags) VALUES (7,1,'order placed',{'order','web'}) IF NOT EXISTS;
INSERT INTO shop.events (shop_id,seq,label,tags) VALUES (7,2,'payment received',{'payment'}) IF NOT EXISTS;
CQL
        touch /var/lib/cassandra/.dbhero-seeded
    ) &
fi
exec /usr/local/bin/docker-entrypoint.sh cassandra -f
