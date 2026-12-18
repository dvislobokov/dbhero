# DB Hero changes to tokio-postgres 0.7.19

Source is the [crates.io package](https://crates.io/crates/tokio-postgres/0.7.19)
with SHA-256 `fe2abe36f278f336bb3c4204c0e700afe15769872a68df39d4c1351e33a2cf69`.
The runtime sources, licenses and README are included. The normalized Cargo
manifest omits upstream tests, benchmarks and their development dependencies.

In `src/simple_query.rs`, `SimpleColumn::type_oid` exposes the type OID from
each PostgreSQL RowDescription. This lets the SQL console execute a simple
query once, including batches with different result types. No separate
Parse/Describe round trip or type catalog lookup is required. The console
tests in `src/db/lab/console.rs` exercise this path.

The stream also exposes the final ReadyForQuery transaction status and
the messages for COPY TO STDOUT and COPY FROM STDIN. DB Hero runs one
command at a time on each console connection. If PostgreSQL requests
stdin data, the console calls `Client::reject_copy_in` and consumes the
original response through ReadyForQuery. CopyFail has no response of
its own, so the connection queues no second response channel for it.
