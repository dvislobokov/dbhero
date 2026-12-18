#!/usr/bin/env bash
# Run only against a fresh server bound to random loopback ports. Test a real
# certificate chain, including the failure without the private test CA.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
container=
cleanup() {
    if [[ -n "$container" ]]; then docker rm -fv "$container" >/dev/null || true; fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT
export DBHERO_CH_PASSWORD="$(openssl rand -hex 18)"
if [[ -n "${GITHUB_ACTIONS:-}" ]]; then echo "::add-mask::$DBHERO_CH_PASSWORD"; fi
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=DB Hero Test CA' \
    -keyout "$tmp/ca.key" -out "$tmp/ca.pem" 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=localhost' \
    -keyout "$tmp/server.key" -out "$tmp/server.csr" 2>/dev/null
printf '%s\n' 'subjectAltName=IP:127.0.0.1,DNS:localhost' 'extendedKeyUsage=serverAuth' > "$tmp/ext"
openssl x509 -req -in "$tmp/server.csr" -CA "$tmp/ca.pem" -CAkey "$tmp/ca.key" \
    -CAcreateserial -days 1 -extfile "$tmp/ext" -out "$tmp/server.crt"
cat > "$tmp/https.xml" <<'XML'
<clickhouse>
  <https_port>8443</https_port>
  <openSSL>
    <server>
      <certificateFile>/etc/clickhouse-server/server.crt</certificateFile>
      <privateKeyFile>/etc/clickhouse-server/server.key</privateKeyFile>
      <verificationMode>none</verificationMode>
    </server>
  </openSSL>
</clickhouse>
XML
# The directory is mode 0700. Only these three files enter the test server.
chmod 644 "$tmp/server.key" "$tmp/server.crt" "$tmp/https.xml"
container=$(docker run -d -p 127.0.0.1::8123 -p 127.0.0.1::8443 \
    -v "$tmp/https.xml:/etc/clickhouse-server/config.d/https.xml:ro" \
    -v "$tmp/server.key:/etc/clickhouse-server/server.key:ro" \
    -v "$tmp/server.crt:/etc/clickhouse-server/server.crt:ro" \
    -e CLICKHOUSE_USER=dbhero -e CLICKHOUSE_PASSWORD="$DBHERO_CH_PASSWORD" \
    -e CLICKHOUSE_DB=dbhero_test -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
    clickhouse/clickhouse-server:25.8)
port() { docker port "$container" "$1/tcp" | sed -n 's/^127\.0\.0\.1://p'; }
DBHERO_CH_PORT=$(port 8123)
DBHERO_CH_TLS_PORT=$(port 8443)
export DBHERO_CH_PORT DBHERO_CH_TLS_PORT DBHERO_CH_CA="$tmp/ca.pem"
for attempt in {1..90}; do
    if curl --silent --fail --max-time 2 --cacert "$DBHERO_CH_CA" \
        -u "dbhero:$DBHERO_CH_PASSWORD" "https://127.0.0.1:$DBHERO_CH_TLS_PORT/?database=dbhero_test" \
        --data-binary 'SELECT version()'; then break; fi
    if (( attempt == 90 )); then
        docker logs --tail 30 "$container" >&2
        exit 1
    fi
    sleep 1
done
ch() { docker exec -i "$container" clickhouse-client --user dbhero --password "$DBHERO_CH_PASSWORD" --multiquery; }
ch <<<'CREATE DATABASE shop'
ch < dev/fixtures/clickhouse.sql
test "$(ch <<<'SELECT count() FROM shop.events')" = 1201
cargo test --locked --release --config profile.release.package.db-hero.debug=1 \
    --bin db-hero 'db::drivers::clickhouse::tests::live_' -- --ignored --test-threads=1
