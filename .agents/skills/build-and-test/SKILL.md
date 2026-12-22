---
name: build-and-test
description: Build, format, lint and test the DB Hero workspace, including feature-matrix checks for dbhero-engine and the GPUI UI tests. Use when verifying any change in this repository.
---

# Build and test DB Hero

Run commands from the repository root. Always pass `--locked` to Cargo: the workspace relies on `Cargo.lock` and `[patch.crates-io]` entries that point at `vendor/`. In Git Bash on Windows, first run `export PATH="$HOME/.cargo/bin:$PATH"`.

## After a code change

1. Format only the workspace packages. Never run `cargo fmt --all` — it would reformat `vendor/`.

   ```sh
   cargo fmt --package dbhero-core --package dbhero-sql --package dbhero-engine --package dbhero-export --package dbhero-ui --package dbhero-palette --package dbhero-editor --package dbhero-grid --package db-hero
   ```

2. Type-check and lint:

   ```sh
   cargo check --locked --all-targets
   cargo clippy --locked --all-targets --message-format=short
   ```

3. Run the tests for the touched area:
   - library crates: `cargo test --locked -p dbhero-core -p dbhero-sql -p dbhero-engine -p dbhero-export -p dbhero-ui -p dbhero-palette -p dbhero-editor -p dbhero-grid`
   - app unit tests: `cargo test --locked --bin db-hero`
   - app unit tests plus GPUI UI tests (`#[gpui::test]`): `cargo test --locked --bin db-hero --features ui-tests`
   - one test: `cargo test --locked --bin db-hero <name> -- --nocapture`

Build and test output is long: redirect it to a log in `target/` (for example `> target/test-crates.log 2>&1`) and print only failures and the summary. When using a test filter, check that the "running N tests" line is not zero.

## Engine feature matrix

`dbhero-engine` has optional drivers (`duckdb`, `mongo`, `redis`, `cassandra`, `clickhouse`, `odbc`) collected in `default = ["all"]`. Any change under `crates/dbhero-engine` must pass:

```sh
cargo check --locked -p dbhero-engine --no-default-features --all-targets
cargo clippy --locked -p dbhero-engine --no-default-features --all-targets --message-format=short
cargo test --locked -p dbhero-engine --no-default-features
```

Also check each feature you touched, for example `cargo check --locked -p dbhero-engine --no-default-features --features duckdb` (the same for `mongo`, `redis`, `cassandra`, `clickhouse`, `odbc`).

## Live databases

Ignored tests need real servers. On Linux with Docker, use the isolated scripts in `dev/`:

- `bash dev/test-redis.sh`
- `bash dev/test-mongodb.sh`
- `bash dev/test-cassandra.sh`
- `bash dev/test-clickhouse.sh`
- `ACCEPT_EULA=Y bash dev/test-drivers.sh` (PostgreSQL, MySQL, MariaDB, SQL Server)

Run only the script for the driver you changed. Packaging and CI details are in [build.md](../../../build.md).

## Running the app

```sh
cargo run --locked
cargo run --locked -- --version
```

The app opens on the SQLite demo database; running `SELECT * FROM main.customers;` should show rows in the grid. Stop only a process you started yourself.
