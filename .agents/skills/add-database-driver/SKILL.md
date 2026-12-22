---
name: add-database-driver
description: Add a new network database driver to DB Hero (registry entry, Connection implementation, Dialect, engine feature, strings, icons, tests, docs). Use for drivers such as Oracle, Firebird, Trino, BigQuery, Elasticsearch and similar.
---

# Add a network database driver

A network driver is a module plus one registry entry. The connection form, profile storage and console wiring read the registry and the `Dialect`, so no per-driver branches belong in `src/connect.rs`, `src/profiles.rs` or `src/shell/tree.rs`. Read the "dbhero-engine" and "Engine features" sections of [ARCHITECTURE.md](../../../ARCHITECTURE.md) first.

## Checklist

1. **Feature** — in `crates/dbhero-engine/Cargo.toml` add `<name> = ["dep:<crate>"]`, mark the crate dependency `optional = true`, and add `<name>` to `all`. Keep `default = ["all"]`.
2. **Driver module** — create `crates/dbhero-engine/src/drivers/<name>.rs` and declare it as `#[cfg(feature = "<name>")] mod <name>;` in `crates/dbhero-engine/src/drivers.rs`. Implement `Connection` from `drivers.rs`: `check`, `catalog`, `describe`, `objects`, `search`, `symbols`, `columns`, `diagram`, `scan`, `start_session`, `closed`, `run`, and `routine_definition` when the server describes routines. Keep pools and caches inside the driver via `profile.state::<T>()`; do not add fields to `Profile`. Background metadata must not share a console's interactive session: interactive requests use one long-lived connection, background reads their own pool.
3. **Registry entry** — add one `DriverInfo` to `DRIVERS` in `crates/dbhero-engine/src/drivers.rs`, wrapped in `#[cfg(feature = "<name>")]`: stable `id` (unique, also the `LOGOS` icon index), `name`, `dialect`, default port/database/user, `database_label`, `has_auth_source`, credential `hint`, `order`, `connect`. Extend the engine/driver enum and every `#[cfg(feature = "...")]` match arm that lists drivers (for example `prepare_with_auth`, `hash_source` and the `DRIVERS`/test consistency checks).
4. **Dialect** — add a variant to `Dialect` in `crates/dbhero-core/src/lib.rs` and override the capability methods that differ from SQL (`highlight_language`, `console_label`, `script_extension`, `default_script`, `has_placeholders`, `checks_syntax`, `can_format`, `flat_schema`, `supports_table_design`, `label`, `ident`, `text_literal`, `mysql`). The compiler lists exhaustive matches that build dialect SQL in `dbhero-engine` (`create/`, `alter/`, `edit/`, `access/`, `browse.rs`, `console.rs`, `symbols.rs`) and `dbhero-sql`.
5. **Profile settings** — drivers that fit `server::Options` reuse existing `Settings` variants in `src/profiles.rs`. Add a variant only for extra fields (as `Settings::Mongodb` does) and extend `Settings::driver_id`, `network` and `from_network` in `src/profiles.rs`, together with the `profile_json_shape_is_stable` test. Saved profiles must keep reading unchanged.
6. **Strings and assets** — add English and Russian messages in `crates/dbhero-core/src/i18n.rs`; add the icon to `LOGOS` in `crates/dbhero-ui/src/lib.rs` (and the icon asset where the existing ones live).
7. **Tests and docs** — unit tests in the driver module; a live script `dev/test-<name>.sh` modelled on the existing ones (isolated container, fixtures, `#[ignore]` Rust tests); steps in `.github/workflows/build.yml` under the `test_drivers` input; a row in the "Live database tests" table in `build.md`; a service in `dev/compose.yaml` when the lab can host it; rows in the driver tables of `PLAN.md`, `README.md`, and release notes in `docs/releases/`.

## Embedded drivers

Embedded engines such as SQLite and DuckDB have no network profile. They add a `Source` variant (`Source::DuckDb(path)`), a `Settings` variant with a `file` field, and hand-written wiring in `crates/dbhero-engine/src/lib.rs`, `console.rs`, `diagram.rs`, `catalog.rs`, `symbols.rs`, `search.rs` and `logging.rs` — all gated by the feature too. DuckDB links its engine through the `duckdb` crate's `bundled` feature, so building it needs a C++ compiler.

## Verify

- `cargo check --locked --all-targets` and the normal test suites (skill `build-and-test`).
- `cargo check --locked -p dbhero-engine --no-default-features --all-targets` and `cargo test --locked -p dbhero-engine --no-default-features`.
- `cargo check --locked -p dbhero-engine --no-default-features --features <name>`.
- Run the app and create a connection with the new driver from the connection dialog.
