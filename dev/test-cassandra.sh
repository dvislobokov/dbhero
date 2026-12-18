#!/usr/bin/env bash
# A private, disposable single-node Cassandra. The same native port accepts
# TLS and plain CQL so the two transports use the very same test data.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
container=
cleanup() {
    if [[ -n "$container" ]]; then docker rm -fv "$container" >/dev/null || true; fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT
DBHERO_CQL_PASSWORD=$(openssl rand -hex 18)
CQL_STORE_PASSWORD=$(openssl rand -hex 18)
export DBHERO_CQL_PASSWORD CQL_STORE_PASSWORD
if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
    echo "::add-mask::$DBHERO_CQL_PASSWORD"
    echo "::add-mask::$CQL_STORE_PASSWORD"
fi
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=DB Hero CQL Test CA' \
    -keyout "$tmp/ca.key" -out "$tmp/ca.pem" 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=localhost' \
    -keyout "$tmp/server.key" -out "$tmp/server.csr" 2>/dev/null
printf '%s\n' 'subjectAltName=DNS:localhost' 'extendedKeyUsage=serverAuth' > "$tmp/ext"
openssl x509 -req -in "$tmp/server.csr" -CA "$tmp/ca.pem" -CAkey "$tmp/ca.key" \
    -CAcreateserial -days 1 -extfile "$tmp/ext" -out "$tmp/server.crt"
openssl pkcs12 -export -in "$tmp/server.crt" -inkey "$tmp/server.key" \
    -certfile "$tmp/ca.pem" -out "$tmp/key.p12" -passout env:CQL_STORE_PASSWORD
chmod 644 "$tmp/key.p12"
DBHERO_PASSWORD="$DBHERO_CQL_PASSWORD" PG_ADMIN=test MYSQL_ROOT=test MARIA_ROOT=test \
    MONGO_ADMIN=test MSSQL_PASSWORD=test docker compose -f dev/compose.yaml --profile cassandra config --quiet
container=$(docker run -d -p 127.0.0.1::9042 \
    -e MAX_HEAP_SIZE=768M -e HEAP_NEWSIZE=160M -e CQL_STORE_PASSWORD \
    -e DBHERO_PASSWORD="$DBHERO_CQL_PASSWORD" \
    -v "$PWD/dev/cassandra.sh:/opt/dbhero/cassandra.sh:ro" \
    -v "$tmp/key.p12:/tmp/cql.p12:ro" --entrypoint bash cassandra:5.0 -ec '
    sed -i "
        /^client_encryption_options:/,/^  require_client_auth:/ {
            s/^  enabled: false/  enabled: true/
            s/^  # optional: true/  optional: true/
            s|^  keystore: .*|  keystore: /tmp/cql.p12|
            s/^  #keystore_password: .*/  keystore_password: $CQL_STORE_PASSWORD\n  store_type: PKCS12/
        }
    " "$CASSANDRA_CONF/cassandra.yaml"
    exec bash /opt/dbhero/cassandra.sh')
DBHERO_CQL_PORT=$(docker port "$container" 9042/tcp | sed -n 's/^127\.0\.0\.1://p')
export DBHERO_CQL_PORT DBHERO_CQL_CA="$tmp/ca.pem"
cql() { docker exec -i "$container" cqlsh -u cassandra -p cassandra "$@"; }
for attempt in {1..100}; do
    if docker exec "$container" test -f /var/lib/cassandra/.dbhero-seeded; then break; fi
    if (( attempt == 100 )) || [[ "$(docker inspect -f '{{.State.Running}}' "$container")" != true ]]; then
        docker logs --tail 40 "$container" >&2
        exit 1
    fi
    sleep 1
done
cql <<'CQL'
CREATE KEYSPACE dbhero_test WITH replication = {'class':'SimpleStrategy','replication_factor':1};
GRANT ALL PERMISSIONS ON KEYSPACE dbhero_test TO dbhero;
CQL
docker exec "$container" cqlsh -u dbhero -p "$DBHERO_CQL_PASSWORD" \
    -e 'SELECT label FROM shop.events WHERE shop_id=7' | grep -q 'payment received'
cargo test --locked --release --config profile.release.package.db-hero.debug=1 \
    --bin db-hero 'db::drivers::cassandra::tests::live_' -- --ignored --test-threads=1
