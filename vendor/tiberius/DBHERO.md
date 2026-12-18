# Tiberius in DB Hero

This is the source of [tiberius 0.13.0](https://crates.io/crates/tiberius/0.13.0) with local changes for the SQL Server console. The crate archive has SHA-256 `e07324791de2bdaed058af4aa433a0b5ec5c0beac407a9797419c19805df2415`. It includes the upstream licenses and README. The manifest omits the examples and external test targets.

* `client/connection.rs` and `tds/stream/token.rs` handle an attention acknowledgement that arrives after the interrupted response ends. On SQL Server 2022 cancelling a WAITFOR returned DONE_ERROR in one message and DONE_ATTN in the next. The session can only be reused after [DONE_ATTN](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-tds/ef2ba0a1-6e4b-46d0-9ace-b6cc849e417a). DB Hero bounds the wait and discards the connection on failure.
* `client.rs` exposes the transaction state from the server's transaction descriptor.
* `tds/codec/token/token_done.rs` and `tds/stream/query.rs` expose the sum of reported row counts, preserving the difference between zero and a missing count. This avoids an extra query that would overwrite `@@ROWCOUNT`.

The regression tests live in `src/db/lab/console.rs` in the application. When updating the dependency, run the SQL Server fixture tests and remove the local patch once the upstream API covers these cases.
