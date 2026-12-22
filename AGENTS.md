# AGENTS.md

Instructions for coding agents (Claude Code, Codex and others) working in this repository. Humans can start with [README.md](README.md); the code layout is in [ARCHITECTURE.md](ARCHITECTURE.md).

## Project in one minute

DB Hero is a Rust 2024 desktop database client built with GPUI and a vendored `gpui-component`. One window hosts several connections; each connection is a `Workspace` with tabs, and each SQL console owns its own database session.

- Root package `db-hero` (`src/`) is the application: window shell, workspaces, dialogs and glue code.
- `crates/` holds eight library crates: `dbhero-core` (`Dialect`, i18n), `dbhero-sql` (pure SQL logic), `dbhero-engine` (drivers and database operations), `dbhero-export` (CSV/JSON/XLSX), `dbhero-ui` (GPUI primitives and assets), `dbhero-palette` (command palette), `dbhero-editor` (SQL editor features), `dbhero-grid` (result grid, plan panel, row editing).
- UI crates never depend on the app. They define host traits (`EditorHost`, `GridHost`, ...) that the app implements in `src/editor_glue.rs` and `src/grid_glue.rs`.
- Drivers: SQLite and DuckDB are embedded; `pg.rs` is PostgreSQL; `server/` is MySQL, MariaDB and SQL Server; `drivers/` is a registry (`DRIVERS`, `Connection`) for ClickHouse, Cassandra, MongoDB and Redis. Optional drivers are Cargo features of `dbhero-engine` (`default = ["all"]`).

Module maps, data flows and "where to change what": [ARCHITECTURE.md](ARCHITECTURE.md).

## Commands

Run commands from the repository root. Keep `--locked` (the workspace relies on `Cargo.lock` and `[patch.crates-io]` for `vendor/`). In Git Bash on Windows prepend Cargo to `PATH`: `export PATH="$HOME/.cargo/bin:$PATH"`.

| Task | Command |
| --- | --- |
| Type-check | `cargo check --locked --all-targets` |
| Lint | `cargo clippy --locked --all-targets --message-format=short` |
| Format workspace packages | `cargo fmt --package dbhero-core --package dbhero-sql --package dbhero-engine --package dbhero-export --package dbhero-ui --package dbhero-palette --package dbhero-editor --package dbhero-grid --package db-hero` |
| Library crate tests | `cargo test --locked -p dbhero-core -p dbhero-sql -p dbhero-engine -p dbhero-export -p dbhero-ui -p dbhero-palette -p dbhero-editor -p dbhero-grid` |
| App tests | `cargo test --locked --bin db-hero` |
| App tests with GPUI UI tests | `cargo test --locked --bin db-hero --features ui-tests` |
| Run the app | `cargo run --locked` |
| Engine without optional drivers | `cargo check --locked -p dbhero-engine --no-default-features --all-targets` and `cargo test --locked -p dbhero-engine --no-default-features` |
| Engine with one driver | `cargo check --locked -p dbhero-engine --no-default-features --features duckdb` (also `mongo`, `redis`, `cassandra`, `clickhouse`, `odbc`) |

Live database tests need Linux with Docker and run from `dev/`: `bash dev/test-redis.sh`, `dev/test-mongodb.sh`, `dev/test-cassandra.sh`, `dev/test-clickhouse.sh`, and `ACCEPT_EULA=Y bash dev/test-drivers.sh` for PostgreSQL, MySQL, MariaDB and SQL Server. Packaging and CI details: [build.md](build.md).

When running a filtered test, check the count in the output — a mistyped filter runs zero tests and still exits successfully.

## Rules

- Never run `cargo fmt --all` and never format `vendor/`. Format only the workspace packages, as shown above.
- Do not change `Cargo.lock` casually. Touch dependencies only when the task needs it; if Cargo must update the lock, run once without `--locked` and say so.
- Do not commit or push unless the user asks.
- Keep `dbhero-engine` building with `--no-default-features`. Gate anything driver-specific with `#[cfg(feature = "<driver>")]`: module, `DRIVERS` entry, enum variants, match arms, fields and helpers. The user-facing fallback is `tr::driver_unavailable()`.
- Respect crate boundaries: feature code belongs in its crate, not in `src/`. When a crate needs workspace state, extend a host trait and implement it in `src/editor_glue.rs` or `src/grid_glue.rs`.
- All user-visible text goes through `dbhero_core::i18n` (`use dbhero_core::i18n as tr;`) and is added in both English and Russian.
- Never concatenate user values into SQL. Quote identifiers with `Dialect::ident`, literals with `Dialect::text_literal`; DDL and DML are rendered from typed changes in `dbhero-engine`.
- Saved profile JSON (`src/profiles.rs`, test `profile_json_shape_is_stable`) and workspace recovery files (`src/history.rs`) must stay backward compatible. Recovery files never contain results or credentials.
- Tests: unit tests sit next to the code in `#[cfg(test)] mod tests`; app UI tests use `#[gpui::test]` and compile only with `--features ui-tests`; live database tests are `#[ignore]` and run through `dev/test-*.sh` or `dbhero-engine`'s `test-support` fixtures.
- Stop only the processes you started.
- Keep docs current: [PLAN.md](PLAN.md) (Russian) for status and roadmap, [ARCHITECTURE.md](ARCHITECTURE.md) for structure, [build.md](build.md) and [docs/guide.md](docs/guide.md) for build and behavior, release notes in `docs/releases/<version>.md`.

## Where to look

| You need to... | Go to |
| --- | --- |
| Add a database driver | [.agents/skills/add-database-driver/SKILL.md](.agents/skills/add-database-driver/SKILL.md) and [build.md#adding-a-driver](build.md#adding-a-driver) |
| Change the result grid, SQL editor or palette | [.agents/skills/ui-crate-feature/SKILL.md](.agents/skills/ui-crate-feature/SKILL.md) |
| Verify a change | [.agents/skills/build-and-test/SKILL.md](.agents/skills/build-and-test/SKILL.md) |
| Prepare a release | [.agents/skills/release/SKILL.md](.agents/skills/release/SKILL.md) |
| Understand the code layout | [ARCHITECTURE.md](ARCHITECTURE.md) |

## Skills

Portable skills live in `.agents/skills/<name>/SKILL.md`: YAML frontmatter with `name` and `description`, then a markdown body. Any agent can read them directly. Claude Code discovers the same skills through thin pointer files in `.claude/skills/<name>/SKILL.md`. To add a skill, create it under `.agents/skills/` and add the pointer file.

`FEATURES.md` (Russian) is a draft of ideas for a paid edition, not a work plan.
