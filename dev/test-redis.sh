#!/usr/bin/env bash
# Temporary standalone Redis with TLS and both password-only and named ACL users.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
container=
cleanup() {
    if [[ -n "$container" ]]; then docker rm -fv "$container" >/dev/null || true; fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT
DBHERO_REDIS_PASSWORD=$(openssl rand -hex 18)
export DBHERO_REDIS_PASSWORD
if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
    echo "::add-mask::$DBHERO_REDIS_PASSWORD"
fi
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=DB Hero Redis Test CA' \
    -keyout "$tmp/ca.key" -out "$tmp/ca.pem" 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=localhost' \
    -keyout "$tmp/server.key" -out "$tmp/server.csr" 2>/dev/null
printf '%s\n' 'subjectAltName=DNS:localhost' 'extendedKeyUsage=serverAuth,clientAuth' > "$tmp/ext"
openssl x509 -req -in "$tmp/server.csr" -CA "$tmp/ca.pem" -CAkey "$tmp/ca.key" \
    -CAcreateserial -days 1 -extfile "$tmp/ext" -out "$tmp/server.crt"
# The main user cannot enumerate via KEYS or read server configuration.
{
    printf 'user default on >%s ~* +ping +select +get\n' "$DBHERO_REDIS_PASSWORD"
    printf 'user dbhero on >%s ~* &* +@all -@admin -@dangerous +select +info\n' "$DBHERO_REDIS_PASSWORD"
    printf 'user restricted on >%s ~* +ping +select +scan +type +get\n' "$DBHERO_REDIS_PASSWORD"
} > "$tmp/users.acl"
container=$(docker run -d -p 127.0.0.1::6379 -p 127.0.0.1::6380 \
    -v "$tmp/users.acl:/tmp/users.acl:ro" -v "$tmp/server.key:/tmp/server.key:ro" \
    -v "$tmp/server.crt:/tmp/server.crt:ro" -v "$tmp/ca.pem:/tmp/ca.pem:ro" \
    --entrypoint sh redis:7-alpine -ec '
    cp /tmp/server.key /tmp/private.pem
    cp /tmp/users.acl /tmp/redis.acl
    chown redis:redis /tmp/private.pem /tmp/redis.acl
    chmod 400 /tmp/private.pem /tmp/redis.acl
    exec /usr/local/bin/docker-entrypoint.sh redis-server --bind 0.0.0.0 \
        --port 6379 --tls-port 6380 --tls-cert-file /tmp/server.crt \
        --tls-key-file /tmp/private.pem --tls-ca-cert-file /tmp/ca.pem \
        --tls-auth-clients no --aclfile /tmp/redis.acl --save ""')
DBHERO_REDIS_PORT=$(docker port "$container" 6379/tcp | sed -n 's/^127\.0\.0\.1://p')
DBHERO_REDIS_TLS_PORT=$(docker port "$container" 6380/tcp | sed -n 's/^127\.0\.0\.1://p')
export DBHERO_REDIS_PORT DBHERO_REDIS_TLS_PORT DBHERO_REDIS_CA="$tmp/ca.pem"
for attempt in {1..30}; do
    if REDISCLI_AUTH="$DBHERO_REDIS_PASSWORD" docker exec -e REDISCLI_AUTH "$container" \
        redis-cli --user dbhero ping 2>/dev/null | grep -q '^PONG'; then break; fi
    if (( attempt == 30 )) || [[ "$(docker inspect -f '{{.State.Running}}' "$container")" != true ]]; then
        docker logs --tail 30 "$container" >&2
        exit 1
    fi
    sleep 1
done
cargo test --locked --release --config profile.release.package.db-hero.debug=1 \
    --bin db-hero 'db::drivers::redisdb::tests::live_' -- --ignored --test-threads=1
