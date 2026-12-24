# DB Hero architecture

DB Hero is a native desktop database client written in Rust with [GPUI](https://www.gpui.rs/) and a vendored `gpui-component`. One window hosts several connections. Every connection has its own workspace with tabs (SQL consoles, table tabs, ER diagrams, monitoring), and every console owns its own database session.

The repository is a Cargo workspace. The root package `db-hero` is the desktop application (`src/`); eight library crates under `crates/` hold the reusable code. The application depends on the crates; the crates never reference the application. UI crates plug into it through host traits (see [Host traits](#host-traits-and-application-glue)).

## Crates

| Crate | Role | Main modules | Uses |
| --- | --- | --- | --- |
| `dbhero-core` | Shared types without I/O: the SQL `Dialect` (quoting, literals, per-dialect capabilities) and translations (`i18n`, imported as `tr`). | `lib.rs`, `i18n.rs` | — |
| `dbhero-sql` | Pure SQL and text logic, no UI or connection state. Table metadata model (`catalog`), statement splitting and name context (`context`), visual query model (`query`), test data generator (`datagen`), source models (`models`), JSON editor tree (`json`), Redis command files (`redis`). | `src/*.rs` | core |
| `dbhero-ui` | GPUI visual primitives and assets: `Icons` (asset source, fonts, `LOGOS`), `Palette` colors, `SurfacePrefs`, dialog motion (`motion`), shared widgets (`row`, `col`, `dialog_frame`, `glyph`), syntax colors. | `lib.rs`, `motion.rs` | — |
| `dbhero-engine` | Drivers and database operations: connections (`Source`), catalog, browsing, search, symbols, execution, console sessions, row edits, DDL rendering, access management, diagrams, PostgreSQL monitoring, export reads, logging, TLS. | see [Engine layering](#dbhero-engine) | core, sql |
| `dbhero-export` | Streaming export of a visible grid or a full result set to CSV, JSON or XLSX (`Format`, `Rows`, `Progress`). | `lib.rs`, `live.rs` | core, sql, engine |
| `dbhero-editor` | SQL console editor features: completion index and popup, hover/definition, signature help, drafts, signature/syntax checks, formatting, Redis commands. | `lib.rs`, `host.rs`, `popup.rs`, `draft.rs`, `tools.rs`, `definition.rs`, `signature.rs`, `grammar.rs`, `redis/` | core, sql, engine, ui |
| `dbhero-palette` | Command palette: searchable command list (`Command`, `PaletteView`, `filter`). | `lib.rs` | ui |
| `dbhero-grid` | Result grid: rendering, selection, columns, paging, tabs, table tabs, row editing (`editing/`), JSON editor, export menu, inspector, query plan panel (`explain/`), presentation options. | `lib.rs`, `host.rs`, `editing.rs`, `columns.rs`, `paging.rs`, `table.rs`, `tabs.rs`, `explain.rs`, `presentation.rs` | core, sql, engine, export, ui, editor |
| `db-hero` (app) | Window, workspaces, tabs, dialogs and all glue code. | `src/` — see [Application map](#application-map-src) | all crates |

`vendor/` is excluded from the workspace and holds `gpui-component` plus patched `tiberius`, `tokio-postgres` and `xattr-compat` (wired through `[patch.crates-io]` in the root `Cargo.toml`). Do not edit `vendor/` unless a dependency fix is the task; do not format it.

## Host traits and application glue

`dbhero-editor`, `dbhero-grid` and `dbhero-palette` contain UI code that reads and changes application state (`Workspace`, `Document`, `Console`). They cannot depend on the app, so each crate defines host traits and works only against them:

- `dbhero-editor` (`host.rs`): `EditorHost`, `EditorDoc`, `EditorConsole`, plus capability traits `CompletionHost`, `DefinitionHost`, `ToolsHost`, `RedisHost`.
- `dbhero-grid` (`host.rs`): `GridHost`, `GridDoc`, plus per-module traits `ResultsHost`, `TableHost`, `EditingHost`, `ChoicesHost`, `DialogHost`, `InlineHost`, `JsonEditorHost`, `ColumnsHost`, `ExportMenuHost`, `InspectorHost`, `PagingHost`, `SelectionHost`, `TabsHost`, `PlanHost`, `ExportHost`. (`ExportStatus` in `lib.rs` is shared state, not a trait.)

Submodule traits use blanket impls, so any workspace that implements the root trait satisfies them:

```rust
impl<V: GridHost> TableHost for V {}
```

The application implements the root traits once:

- `src/editor_glue.rs`: `EditorHost for Workspace`, `EditorDoc`/`EditorConsole` for `Document`/`Console`.
- `src/grid_glue.rs`: `GridHost for Workspace`, `GridDoc for Document`.

When adding a feature to one of these crates:

1. Put the logic and rendering in the crate. Add the workspace methods it needs (data getters, actions) to the host trait, with defaults when sensible, and implement them in the glue file.
2. Do not import `db-hero` types into a crate; if the crate needs a type that only the app has today, move a small neutral type into the crate or `dbhero-core`/`dbhero-sql`.
3. `src/main.rs` imports the crates' public items (`use dbhero_ui::*;`, host traits, etc.) and app submodules start with `use super::*;`. New app submodules should follow this pattern or import explicitly.

## Application map (`src/`)

- **Boot** — `main.rs`: `--version` shortcut, logging and TLS init, `init_components` (GPUI, editor, designer, grid, syntax grammars), opens `shell::Shell` inside `Root`.
- **Window and sessions** — `shell.rs`: `Shell` owns sessions (one per connection `Workspace`), the active session, the connection manager, persistent connection list, settings and dialogs.
  - `shell/tree.rs` (+ `menu.rs`, `search.rs`, `databases.rs`, `schema_actions.rs`): Objects tree, context menu, server-side prefix search, sibling databases, schema actions.
  - `shell/saved.rs` lists disconnected entries at startup, hides IDs with an open session and handles reconnect and explicit removal. Reading the list requires no credentials or network access.
  - `shell/settings.rs` (+ `settings/view.rs`, `sections.rs`, `controls.rs`): preferences dialog and `Preferences::current(cx)`.
- **Connection workspace** — Each `Workspace` (`main.rs`) owns one connection's catalog, tabs (`Document` in `documents.rs` with `Content::{Sql, PlanFile, Monitor, Diagram, Table, Designer}` and `Page`), history and dialogs.
  - `profiles.rs` defines connection `Settings` and the per-window `Store` for configuration paths and atomic updates to `databases.json`. The JSON shape stays compatible with existing connections. Credentials live in the OS credential store.
  - `connect.rs` adds or updates an entry after a successful **Connect**. **Test** and the built-in demo skip persistence.
  - `scope.rs`: per-console PostgreSQL search path.
  - `catalog.rs`, `catalog/cache.rs`: catalog loading, tree state, completion index, detail cache.
  - `run.rs`, `run/journal.rs`: one in-flight job per tab, cancellation, run history.
  - `parameters.rs`: prompt for named script parameters.
  - `history.rs`, `files.rs`: workspace recovery and tab layout under `~/.config/dbhero/workspaces/` (no results or credentials).
- `src/explain.rs` requests plans through the console session. `src/files.rs` opens saved `.sqlplan` files as read-only, transient tabs. Both paths use the SQL Server parser in `crates/dbhero-grid/src/explain/mssql.rs`. The graph (`explain/graph.rs`) and tree (`explain.rs`) share operator indices and selection.
- **Feature UI** (dialogs and tabs built on engine/sql crates):
  - `commands.rs` — command palette commands (`dbhero_palette::Command`).
  - `builder.rs` — visual query builder (`dbhero_sql::query`).
  - `generator.rs` — test data generator dialog (`dbhero_sql::datagen`).
  - `model_export.rs` — model export dialog (`dbhero_sql::models`).
  - `designer.rs` (+ `designer/{draft,form,view,messages,tab,tab_view}.rs`) — create-table modal and the tab-based table designer (`TableDesigner` in `tab.rs`/`tab_view.rs` for both new and existing tables).
  - `admin.rs` (+ `admin/{fields,permissions,table,view,...}.rs`) — schema and access management.
  - `diagram.rs` (+ `diagram/{scene,layout,paint,svg,view,interactions}.rs`, `diagram/draft.rs`, `diagram/form.rs`) — ER diagram tab with editable draft tables and links (`draft::build` renders DDL through `dbhero_engine::create`), layout, SVG export and the property sidebar.
  - `monitor.rs` (+ `monitor/{charts,view}.rs`) — PostgreSQL monitoring tab.
  - `browser.rs` — table page shell (Data/Structure/DDL tabs and toolbar).
- **Tests** — `caret_tests.rs`, `engine_tests.rs`, `grid_glue/ui_tests.rs`, `grid_glue/tabs_ui_tests.rs`; crate unit tests live next to the code with `#[cfg(test)] mod tests`.

## `dbhero-engine`

`Source` (`lib.rs`) is the connection kind:

| Variant | Backing code |
| --- | --- |
| `Demo(Arc<Demo>)` | In-memory SQLite demo database with sample schema. |
| `File(PathBuf)` | SQLite file via `rusqlite` (`lib.rs`, `console/sqlite.rs`). |
| `DuckDb(PathBuf)` (`cfg(feature = "duckdb")`) | Embedded DuckDB (`duck.rs`, `console/duck.rs`, `diagram/duck.rs`). |
| `Postgres(Arc<pg::Profile>)` | Native PostgreSQL (`pg.rs`, `pg/console.rs`, `pg/streaming.rs`, `pg/tls.rs`). |
| `Server(Arc<server::Profile>)` | MySQL, MariaDB and SQL Server (`server/`: `metadata.rs`, `console.rs`, `create/`, `alter/`, `access/`, `diagram/`, `mssql/` with TDS and Windows Shared Memory via ODBC). |
| `Driver(Arc<drivers::Profile>)` | Network drivers with their own query protocol. |

Protocol drivers (`drivers.rs`) are described by the `DRIVERS` registry of `DriverInfo` entries (stable `id`, name, dialect, default port/database/user, field labels, hint, order, `connect`) and implement the `Connection` trait (`check`, `catalog`, `describe`, `objects`, `search`, `symbols`, `columns`, `diagram`, `scan`, `start_session`, `closed`, `run`, optional `routine_definition`). Per-driver caches live in `Profile::state::<T>()`. Modules: `drivers/clickhouse`, `drivers/cassandra`, `drivers/mongo`, `drivers/redisdb`.

Cross-cutting operations, shared by all sources: `catalog` (object listing), `browse` (server-side table paging/filter/sort), `search` (prefix search), `symbols` (completion metadata), `diagram` (foreign-key metadata), `console` (one physical session per console; `snapshot.rs`), `execution` (`Read`, `Cancel`, `Namespace` — request state belongs to one execution), `create`/`alter`/`edit`/`access` (typed edits rendered to SQL), `stats` (PostgreSQL monitoring), `error`, `tls`, `logging`, `lab` (opt-in live integration tests using `dev/fixtures` and `dev/test-*.sh`).

SQL is rendered from typed changes with the dialect's identifier quoting and literals (`dbhero_core::Dialect::ident`, `text_literal`); never concatenate user values into SQL text.

### Engine features

`crates/dbhero-engine/Cargo.toml`:

| Feature | Enables |
| --- | --- |
| `default` | `all` |
| `all` | `duckdb`, `mongo`, `redis`, `cassandra`, `clickhouse`, `odbc` |
| `duckdb` | Embedded DuckDB and its C++ sources (needs a C++ compiler). |
| `mongo`, `redis`, `cassandra`, `clickhouse` | The matching driver in `drivers/` and its `DRIVERS` entry. |
| `odbc` | Windows SQL Server integrated auth / Shared Memory (`server/mssql/local.rs`). |
| `test-support` | Test fixtures (`lab`) for integration tests in other crates. |

Optional drivers must be gated consistently: the module, `DRIVERS` entry, `Server`/driver enum variants, `match` arms, struct fields and helper functions (`#[cfg(feature = "...")]`, `#[cfg_attr(not(...), allow(dead_code))]`). When a driver is compiled out, user-facing calls return `tr::driver_unavailable()`. The crate must build and pass tests with `--no-default-features`.

## Data flow examples

- **Run SQL:** `Console` editor → `Workspace::execute` → `run.rs` job → `dbhero_engine::console::Session` (console's own connection) → `Grid` → `Document.output` (`dbhero_grid::Output`) → grid rendering. Closing or reordering a tab cannot redirect a reply.
- **Open a table:** tree click → `Workspace::open_table_with` → `dbhero_engine::browse` → `Output` grid or structure/DDL pages (`browser.rs`).
- **Edit rows:** `dbhero_grid::editing` draft modal → `dbhero_engine::edit` commits one transaction, checking original values → reload page.
- **Create/alter table:** `designer` draft (modal or `TableDesigner` tab) → `dbhero_engine::create`/`alter` renders SQL from the typed diff → preview → console.
- **Design tables on a diagram:** ER draft tables/links in `SavedDiagram.draft` → `diagram::draft::build` renders `CREATE TABLE` statements (dependency order, validation errors) → **Create tables** applies them sequentially in the background → catalog refresh and created drafts removed.
- **Result pages** use `RowSink::shared_row` to share `Arc<Vec<Cell>>` between a console's in-memory snapshot and its grid. If the result exceeds the initial page size, the snapshot spills to a temporary file with a sparse row index.
- **Export** goes through `dbhero_grid::export_menu` → `dbhero_export::save(path, Format, Rows, Progress)`. For `Rows::All`, a console reads the captured result without executing SQL again. A table runs a fresh scan with the current filters. PostgreSQL streams table pages and exports one row at a time through `pg/streaming.rs`. Previews use `LIMIT` and `OFFSET`. Full exports start with 16 rows and adjust the next cursor fetch to the observed row size, targeting 16 MiB per round trip with a maximum of 512 rows. The driver can deliver a row larger than that target.
- **Completion:** `dbhero_editor` combines `dbhero_sql::context` with `dbhero_engine::symbols` metadata cached in `Index`.

## Where to change what

| Task | Start here |
| --- | --- |
| New network driver | `crates/dbhero-engine/src/drivers.rs` (`DRIVERS`, `Connection`), `crates/dbhero-engine/src/drivers/<name>.rs`, `Dialect` in `crates/dbhero-core/src/lib.rs`, feature in `crates/dbhero-engine/Cargo.toml`, strings in `crates/dbhero-core/src/i18n.rs`, icon in `crates/dbhero-ui/src/lib.rs` (`LOGOS`), `src/profiles.rs` only for extra settings. See [`build.md`](build.md#adding-a-driver). |
| Dialect-specific SQL | `crates/dbhero-core/src/lib.rs` (`Dialect`), `crates/dbhero-engine/src/{create,alter,edit,access,browse}.rs`, `crates/dbhero-sql/src/{query,models,datagen}.rs`. |
| Result grid UI | `crates/dbhero-grid/src/` (`lib.rs`, `columns.rs`, `editing.rs`, `presentation.rs`), preferences in `src/shell/settings*`. |
| SQL editor features | `crates/dbhero-editor/src/` (`lib.rs`, `popup.rs`, `draft.rs`, `tools.rs`, `definition.rs`, `signature.rs`), glue in `src/editor_glue.rs`. |
| Table metadata model | `crates/dbhero-sql/src/catalog.rs`; loaders in `crates/dbhero-engine/src/catalog.rs`, `server/metadata.rs`, driver `metadata.rs`. |
| UI text | `crates/dbhero-core/src/i18n.rs` (English and Russian together). |
| Command palette entry | `src/commands.rs`. |
| Settings | `src/shell/settings.rs`, `GridOptions` in `crates/dbhero-grid/src/presentation.rs`, `EditorOptions` in `dbhero-editor`. |
| Colors, fonts, icons | `crates/dbhero-ui/src/lib.rs`, `assets/`, `design/icons/`. |

## Conventions

- UI strings always go through `tr::` and are added in both languages.
- Identifiers are carried as raw names; quoting happens only when SQL is rendered.
- Saved profile JSON shape is covered by `profile_json_shape_is_stable` in `src/profiles.rs`; old profiles must keep reading.
- Workspace recovery (`src/history.rs`) stores tab text and layout only, never query results or credentials.
- One session per console; background metadata reads use separate connections or pools.
- Formatting and tests are per package — never run `cargo fmt --all` (it would touch `vendor/`).
