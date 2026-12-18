#!/usr/bin/env bash
# A private, temporary single-node replica set for real transactions and SCRAM.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
container=
cleanup() {
    if [[ -n "$container" ]]; then docker rm -fv "$container" >/dev/null || true; fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT
DBHERO_MONGO_PASSWORD=$(openssl rand -hex 18)
DBHERO_MONGO_ADMIN=$(openssl rand -hex 24)
export DBHERO_MONGO_PASSWORD DBHERO_MONGO_ADMIN
if [[ -n "${GITHUB_ACTIONS:-}" ]]; then
    echo "::add-mask::$DBHERO_MONGO_PASSWORD"
    echo "::add-mask::$DBHERO_MONGO_ADMIN"
fi
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=DB Hero MongoDB Test CA' \
    -keyout "$tmp/ca.key" -out "$tmp/ca.pem" 2>/dev/null
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=localhost' \
    -keyout "$tmp/server.key" -out "$tmp/server.csr" 2>/dev/null
printf '%s\n' 'subjectAltName=DNS:localhost' 'extendedKeyUsage=serverAuth,clientAuth' > "$tmp/ext"
openssl x509 -req -in "$tmp/server.csr" -CA "$tmp/ca.pem" -CAkey "$tmp/ca.key" \
    -CAcreateserial -days 1 -extfile "$tmp/ext" -out "$tmp/server.crt"
cat "$tmp/server.key" "$tmp/server.crt" > "$tmp/server.pem"
openssl rand -base64 256 > "$tmp/member.key"
container=$(docker run -d -p 127.0.0.1::27017 \
    -v "$PWD/dev/mongo-sample.js:/opt/dbhero/shop.js:ro" \
    -v "$tmp/member.key:/tmp/member.key:ro" -v "$tmp/server.pem:/tmp/server.pem:ro" \
    -v "$tmp/ca.pem:/tmp/ca.pem:ro" --entrypoint bash mongo:7.0 -ec '
    install -m 400 -o mongodb -g mongodb /tmp/member.key /tmp/rs.key
    install -m 400 -o mongodb -g mongodb /tmp/server.pem /tmp/mongo.pem
    exec /usr/local/bin/docker-entrypoint.sh mongod --replSet rs0 --bind_ip_all \
        --auth --keyFile /tmp/rs.key --tlsMode allowTLS --tlsCertificateKeyFile /tmp/mongo.pem \
        --tlsCAFile /tmp/ca.pem --tlsAllowConnectionsWithoutCertificates')
DBHERO_MONGO_PORT=$(docker port "$container" 27017/tcp | sed -n 's/^127\.0\.0\.1://p')
export DBHERO_MONGO_PORT DBHERO_MONGO_CA="$tmp/ca.pem"
mongo() {
    docker exec -e DBHERO_MONGO_PASSWORD -e DBHERO_MONGO_ADMIN "$container" mongosh --norc --quiet \
        'mongodb://127.0.0.1:27017/admin?directConnection=true&serverSelectionTimeoutMS=2000' --eval "$1"
}
for attempt in {1..40}; do
    if mongo 'db.runCommand({ping:1})' >/dev/null 2>&1; then break; fi
    if (( attempt == 40 )) || [[ "$(docker inspect -f '{{.State.Running}}' "$container")" != true ]]; then
        docker logs --tail 30 "$container" >&2
        exit 1
    fi
    sleep 1
done
mongo 'rs.initiate({_id:"rs0",members:[{_id:0,host:"localhost:27017"}]})'
mongo 'for (let i=0;i<60&&!db.hello().isWritablePrimary;i++) sleep(500);
    if (!db.hello().isWritablePrimary) quit(1);
    db.createUser({user:"setup",pwd:process.env.DBHERO_MONGO_ADMIN,
        roles:[{role:"userAdminAnyDatabase",db:"admin"}]});
    db.auth("setup",process.env.DBHERO_MONGO_ADMIN);
    db.createUser({user:"dbhero",pwd:process.env.DBHERO_MONGO_PASSWORD,
        roles:[{role:"readWrite",db:"dbhero_test"},{role:"readWrite",db:"shop"}]})'
unset DBHERO_MONGO_ADMIN
mongo 'db.auth("dbhero", process.env.DBHERO_MONGO_PASSWORD);
    load("/opt/dbhero/shop.js");
    if (db.getSiblingDB("shop").orders.countDocuments({}) !== 3) quit(1)'
cargo test --locked --release --config profile.release.package.db-hero.debug=1 \
    --bin db-hero 'db::drivers::mongo::tests::live_' -- --ignored --test-threads=1
