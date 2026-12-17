# DB Hero

DB Hero is a read-only desktop client for PostgreSQL and SQLite, written in Rust with [GPUI](https://www.gpui.rs/). Open a few databases in one window, write SQL in separate consoles, and switch between a result grid and the PostgreSQL plan that produced it.

The app starts with a small SQLite database in memory, so you can try it without a server or an account.

![DB Hero showing the PostgreSQL plan for a customer revenue query. The nested loop uses the customers_pkey index 21 times.](docs/postgres-plan.png)

## Run from source

Use a current stable Rust toolchain. On Windows, use the MSVC toolchain and install the **Desktop development with C++** workload from Visual Studio Build Tools, including the Windows SDK.

```sh
git clone https://github.com/dvislobokov/dbhero.git
cd dbhero
cargo run --locked
```

On Ubuntu 24.04, install the packages listed in the [build workflow](.github/workflows/build.yml) before running Cargo. The [desktop packaging script](dev/package-desktop.sh) also supports macOS.

## Download a build

Open a successful [Build run](https://github.com/dvislobokov/dbhero/actions/workflows/build.yml) and scroll to **Artifacts**. Windows users can unzip `dbhero-windows-x86_64` and run `db-hero.exe`. The Linux download contains a tarball. Extract it and run `./usr/bin/db-hero` from the extracted directory. The archive also includes the desktop entry and icon.

Pushes to `main` and pull requests run the tests and compile both platforms. Builds are available for 14 days. You can also start a build from **Run workflow**.

## Settings

Click the sliders next to **Objects** or press **Ctrl+,** (**Cmd+,** on macOS). DB Hero starts in Russian. Choose **Основные → English → Сохранить** to switch languages. **Appearance** controls the light and dark themes. **Editor** previews the SQL font size before you save.

Changes apply to all open connections and persist in `~/.config/dbhero/settings.json`. Existing tab names, SQL text and results stay as they are.

## Try it in the demo

Open a console with **Ctrl+T** and run this query with **Ctrl+Enter**. It finds the three cities with the most revenue in the demo shop.

```sql
SELECT c.city, count(*) AS orders, sum(o.total) AS revenue
FROM customers AS c
JOIN orders AS o ON o.customer_id = c.id
GROUP BY c.city
ORDER BY revenue DESC, c.city
LIMIT 3;
```

Select part of a script to run just that selection. With no selection, DB Hero runs the statement under the cursor. **Ctrl+Space** opens completions, **Tab** accepts a suggestion, and **Enter** starts a new line.

The grid initially shows up to 200 rows. Sorting and filtering apply to the loaded rows. You can export those rows to CSV, JSON, or Excel, or stream the full result to a file. A full export runs the query again, so the data may have changed since the preview.

## Read a PostgreSQL plan

The [indexed query](dev/explain-index.sql) and the [sequential scan query](dev/explain-scan.sql) calculate the same customer rankings on the [sample database](dev/seed.sql). They differ in one expression.

```sql
WHERE c.id = o.customer_id
WHERE c.id + 0 = o.customer_id
```

On the sample database, the first version used `customers_pkey`. The second scanned `customers` for each of the 21 qualifying orders. Look under **Nested Loop → Limit** in the plan. With only three customers, the useful comparison is the scan type and loop count. Timings on this dataset tell you very little.

Choose **План → EXPLAIN** for an estimate. **EXPLAIN ANALYZE** asks for confirmation because it executes the query without the preview limit. Click a node to inspect its details or copy the whole plan as JSON.

## Working with a database

- Expand a schema to inspect tables, views, columns, indexes, foreign keys, and triggers. PostgreSQL also exposes routines, types, sequences, and extensions.
- Type an alias followed by a dot to see its columns. Function suggestions include signatures and return types when the database provides them.
- Each console keeps its own text, history, and results while you switch connections. **Ctrl+Shift+T** reopens the most recently closed tab for the current database.

### Local files

Connection settings live in `~/.config/dbhero/databases.json`. Saved usernames and passwords go to Windows Credential Manager, macOS Keychain, or a Linux Secret Service provider.

DB Hero stores open tabs and up to 30 recently closed tabs per source in `~/.config/dbhero/workspaces/`. **SQL drafts are plain text.** Any secrets typed into a query will be in the draft too. Restoring a workspace doesn't run its SQL or reload result rows.

## Roadmap

1. **Schema selection per console.** Show the effective PostgreSQL search path and keep the original schema context when exporting a result.
2. **Query cancellation and diagnostics.** Stop a running query and highlight the error location reported by the server.
3. **Large tables.** Add paging, server-side sorting and filters, and range selection in the grid.
4. **More drivers.** Start with MySQL and MariaDB. The editor already knows some syntax for other databases, but only PostgreSQL and SQLite have working connections.

The [development plan](PLAN.md) tracks the remaining work in Russian.

## Tests

```sh
cargo test --locked
```

Tests that need a live database or the OS credential store are skipped by default. See the [development notes](dev/README.md) for the local Compose setup and integration tests.
