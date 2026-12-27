# DB Hero user guide

[Overview](../README.md) · [Download](https://github.com/dvislobokov/dbhero/releases) · [Release notes](releases/0.1.12.md) · [Build and test](../build.md)

- [Try the SQLite demo](#try-it-in-the-demo) and [build a query](#build-a-query).
- [Connect to a database](#connecting-to-a-database), [browse results](#work-with-results) and [edit rows](#edit-rows).
- [Generate test data](#generate-test-data), [export models](#export-models) and [manage schemas and permissions](#structure-and-access).
- [Design tables on an ER diagram](#design-tables-on-a-diagram), [inspect SQL Server plans](#execution-plans) and [monitor PostgreSQL](#postgresql-monitoring).
- [Command palette](#command-palette), [keyboard shortcuts](#keyboard-shortcuts) and [settings](#settings).

![DB Hero showing the SQLite catalog, a query and customer revenue by city](screenshots/workspace.png)

## Download DB Hero

**[Latest DB Hero release](https://github.com/dvislobokov/dbhero/releases/latest)** &nbsp;·&nbsp; [SHA-256 checksums](https://github.com/dvislobokov/dbhero/releases/latest/download/SHA256SUMS.txt)

| Download | Start DB Hero |
| --- | --- |
| [Windows x64 · ZIP](https://github.com/dvislobokov/dbhero/releases/latest/download/dbhero-windows-x86_64.zip) | Extract the archive and run `db-hero.exe`. |
| [Linux x64 · TAR.GZ](https://github.com/dvislobokov/dbhero/releases/latest/download/dbhero-linux-x86_64.tar.gz) | Extract the archive and run `./usr/bin/db-hero`. Built on Ubuntu 24.04. A desktop entry and icon are included. |
| [macOS Apple Silicon · DMG](https://github.com/dvislobokov/dbhero/releases/latest/download/dbhero-macos-arm64.dmg) | Open the image and drag DB Hero to Applications. Release images through 0.1.12 have no Developer ID signature or notarization. |

New installations start in English. Upgrading keeps your language preference. Press <kbd>Ctrl</kbd> + <kbd>,</kbd> (on macOS, <kbd>⌘</kbd> + <kbd>,</kbd>) and open **General** to switch between English and Russian.

## Try it in the demo

Open the built-in SQLite shop, `shop_demo`. It runs in memory and needs no credentials. Open a console with **Ctrl+T** and run this query with **Ctrl+Enter**. It reproduces the customer totals in the first screenshot.

```sql
SELECT c.name, c.city, COUNT(o.id) AS orders,
       SUM(o.total) AS revenue, ROUND(AVG(o.total), 2) AS avg_order
FROM customers AS c
JOIN orders AS o ON o.customer_id = c.id
GROUP BY c.id, c.name, c.city
ORDER BY revenue DESC, c.id;
```

Select part of a query to run just that selection. With no selection, DB Hero runs the statement under the cursor. To try a parameter, add `WHERE c.orders >= :minimum` just before `GROUP BY` and enter a number when prompted. The editor and run history keep the placeholder.

### Build a query

Open **Query builder** in the SQL console toolbar. In the demo, start with `main.orders` and join `main.customers`. The builder uses the foreign key to suggest `orders.customer_id = customers.id`. Pick the columns you want, add a condition on `total` and sort by that column. Check the SQL preview as you go.

**Open in console** puts the statement in a new tab for editing. Each join in the builder uses one pair of columns. For a composite foreign key, add the remaining comparisons to `ON` in the console before running the query. **Run** opens the tab and executes the preview immediately.

The builder supports PostgreSQL, SQLite, DuckDB, MySQL, MariaDB, SQL Server and ClickHouse.

## Browse and edit

| [Edit rows](#edit-rows) | [Create a table](#create-a-table) |
| --- | --- |
| [![Two pending customer edits](screenshots/edit-rows.png)](screenshots/edit-rows.png) | [![Table designer with live SQLite DDL](screenshots/create-table.png)](screenshots/create-table.png) |
| Double-click a cell, review the batch and commit it in one transaction. | Define columns, keys, checks and indexes as you read the generated SQL. |

### Work with results

- Click the pin beside **Export** to keep a result. When a script returns several results, each tab has its own pin. Unpin a result to replace it on the next run. Closing the console releases all of its results.
- While **Loading remaining rows** is visible, the first page is a preview. Wait for the run to finish before paging, exporting or pinning.
- The default page contains up to 200 rows. Search filters the current page. In a table tab, sort a column or right-click a heading to filter the whole table on the server. In a SQL result, sorting works on the current page. Add an explicit `ORDER BY` with a unique tie breaker for reliable paging.
- Drag across cells or extend a selection with Shift and the arrow keys. Ctrl+C copies the range as tab-separated text. Ctrl+Shift+C includes the headings.
- Drag a column edge to resize it, or double-click to fit the values. Right-click a heading to pin or hide it. In a query result, double-click a value to inspect JSON, XML, binary data or long text. In a table, right-click a row to follow a foreign key.
- Open **Export**, choose the visible rows or the full result, then pick CSV, JSON or Excel. A page export uses the visible columns in display order. A full export from the SQL console uses the rows captured during the run. A full export from a table reads the database again with the current server-side filters.
- For a PostgreSQL table with large JSON or binary values, keep a small page open and choose the full export. DB Hero processes rows as they arrive and adjusts how many it requests at a time. The page size does not limit the number of exported rows.

### Edit rows

Open a table from **Objects**. Click **+** or press **Insert** to add a draft row, even in an empty table. Leave generated columns at `DEFAULT` to let the database fill them in. Double-click a cell or press **F2** to edit it. **Shift+F2** opens the whole row. Click **−** to remove a draft or mark a saved row for deletion.

Press **Ctrl+S** (**Cmd+S** on macOS) to review the SQL and parameters, then click **Commit**. DB Hero applies the batch in one transaction. If the database rejects a value or denies permission, the grid shows the error and keeps the drafts. If the connection drops during commit, check the database before retrying.

Updates and deletes use the original primary key. Without a key, DB Hero matches all original column values. A missing, changed or ambiguous match rolls back the batch. Grid editing is available for ordinary transactional tables. To open them in inspection mode, enable **Sorting and editing → Open tables as read-only**.

### Generate test data

Right-click a table in **Objects** and choose **Generate data…**. This command works on tables in the seven databases supported by the [query builder](#build-a-query). Start with a small row count in a disposable database. Review the suggested generator for each column. For a foreign key such as `orders.customer_id`, you can sample IDs from the referenced table. For a numeric sequence, `auto` starts after the current maximum.

**New values** changes the preview. Choose **Open in console** to review the generated SQL without writing anything. **Insert rows** opens a console and immediately runs the script. You can generate up to 10,000 rows per run in batches of 500. On ClickHouse, batches run without a wrapping transaction, so earlier inserts can remain if you stop the script.

### JSON and enums

In the SQLite demo, open `main.orders` and double-click a `details` cell. Search for `sku`, select the match and choose **Copy path** to get `$.items[0].sku`. **Copy SQL** gives you the expression for your database.

Edit the source and click **Apply to draft** to include the document in your next commit. Use **Set SQL NULL** to clear the cell, or type `null` to store a JSON value. Query results open in a read-only viewer.

For PostgreSQL enums and MySQL or MariaDB `ENUM` columns, double-click a cell and choose a value from the list. Labels appear in their declared order.

### Create a table

In **Objects**, right-click the target below or its **Tables** folder and choose **Create table**. Add columns, defaults, keys, foreign keys, checks and indexes. The SQL preview changes as you work. Choose **Review SQL**, check the database and statements, then click **Create table**.

Choose **Create table in designer** to work in a tab. Type the table name, choose **Add ID** for an auto-incrementing primary key and use **Add column** for the other fields. Open **Indexes** to choose the columns of each index in order. Check **SQL preview** before you click **Create table**.

[![A new SQLite table in the designer with a live CREATE TABLE preview](screenshots/table-designer-new.png)](screenshots/table-designer-new.png)

| Engine | Where to start | Options |
| --- | --- | --- |
| SQLite | Connection or `main` | `STRICT`, `WITHOUT ROWID`, `AUTOINCREMENT` and partial indexes |
| PostgreSQL | Schema, e.g. `workbench` in the sample database | Comments, storage, partitioning, tablespaces, owner and grants |
| MySQL and MariaDB | Database | InnoDB, `AUTO_INCREMENT`, generated columns and inline indexes |
| SQL Server | Schema | `IDENTITY`, computed columns, included columns and filtered indexes |

To keep a SQLite table after closing the app, use **Connection → SQLite → Create database file** and connect to the new file. Tables in `shop_demo` disappear when you disconnect.

## Structure and access

### Export models

Right-click a table, schema or database in **Objects** and choose **Export to models…**. Pick Go, C#, Java (JPA), Kotlin, TypeScript, Rust, Python (dataclasses) or Prisma. Review the generated field types and nullability, then copy the code or save it to a file.

Try exporting the SQLite demo schema to Prisma to see both sides of the relationship between customers and orders. Model export uses catalog metadata and leaves the database unchanged. It is unavailable for MongoDB and Redis.

### Table and permission editors

| [Modify a table](#modify-a-table) | [Manage access](#manage-access) |
| --- | --- |
| [![Adding a status column and an index to the SQLite orders table](screenshots/modify-table.png)](screenshots/modify-table.png) | [![Previewing a PostgreSQL GRANT SELECT for the analysts role](screenshots/object-privileges.png)](screenshots/object-privileges.png) |

### Modify a table

In the demo, right-click `main.orders` and choose **Modify table**. Add a `status` column of type `TEXT`, enter `'pending'` as its default and check **Required (NOT NULL)**. Add an index named `idx_orders_status` and select `status`. Click **Review SQL** to compare the changes with the current table. **Apply changes** runs the statements and reloads the open table.

Choose **Open in table designer** to edit the same table in a tab. The **Columns** and **Indexes** grids share one draft. Drag the divider to resize **SQL preview** or click its heading to collapse it. Expand **Warnings** to review dependencies before applying the changes. You can switch tabs without losing the draft. Closing a changed tab asks before discarding it.

On PostgreSQL, MySQL, MariaDB and SQL Server, select **PK** on each column that belongs to the primary key. Check the preview for a dropped constraint, the new key and any `NOT NULL` changes. SQLite keeps the existing primary key because changing it would require rebuilding the table.

**Before applying changes**, commit or discard pending edits in the data grid. A schema change can clear them. Use one editor per table and wait for the operation to finish before closing the tab. To keep unfinished work across restarts, use **Copy SQL** and save the text. Workspace recovery reopens the designer without its unapplied changes.

| Columns | Indexes |
| --- | --- |
| [![Adding a column to customers](screenshots/table-designer-existing.png)](screenshots/table-designer-existing.png) | [![Choosing the columns of an index](screenshots/table-designer-indexes.png)](screenshots/table-designer-indexes.png) |

On the five engines listed in the table designer section you can rename tables, add or drop indexes, and add, rename or drop columns. Select a column to see its indexes. SQLite uses native operations and disables changes that require rebuilding the table. MySQL and MariaDB combine the changes into one `ALTER TABLE` statement.

DB Hero checks the table definition again before applying your changes. If another client changed it, copy the draft SQL and reopen the editor to review the new structure.

### Manage access

- **Create schema** on a PostgreSQL or SQL Server database lets you pick an owner and grant initial privileges. On MySQL and MariaDB, choose **Create database** and grant access separately.
- **Roles and members** lists the accounts and roles visible to your connection. Create a role or select a member and choose a role to grant. Choosing a role the member already holds prepares a revocation.
- **Object privileges** shows direct grants on a schema, table or view. In MySQL and MariaDB you can also open it on the database. For example, choose `analysts` on `public.customers`, check **SELECT** and review the generated `GRANT`. Revoking a direct grant can leave access through another role.

DB Hero checks your permissions again when you apply the change. SQLite has no role management in DB Hero.

## ER diagrams

Right-click a database, schema or table in **Objects** and choose **ER diagram**. In the demo, try `main.customers`. Its diagram shows the foreign key to `cities` and the incoming reference from `orders`. A table diagram follows direct relationships in both directions. A schema diagram stays within that schema.

![The sales schema in PostgreSQL. Selecting orders highlights the customer, payment, shipment and line item relationships.](screenshots/er-diagram.png)

- Select a line to see the constraint and column pairs. Click **JOIN** to draft a query in a new console. Check it before pressing **Ctrl+Enter**.
- Search for a table or column with **Ctrl+F**. Press **Enter** to step through matches. Double-click a table to open its rows.
- Drag tables or the background, scroll to zoom and press **0** to fit the diagram. **Keys only** hides fields outside primary and foreign keys. **SVG** exports the whole diagram with the current layout and field visibility.

### Design tables on a diagram

You can add new tables to a diagram and link them to each other or to existing catalog tables, then create them in one step.

1. Choose **New table**. Select the [card marked *draft*](screenshots/er-inspector.png) to edit the schema, table name and columns in the right panel. Set each column's name, type and default, then choose **PK**, **NOT NULL** or **Auto** as needed. Closing the panel keeps the draft. The delete action is in the footer.
2. Click the [type selector](screenshots/er-column-types.png) under a column name. Pick a type for the current database or narrow the list by typing. For a custom declaration such as `varchar(120)`, type it in the search box and choose **Use “varchar(120)”**. Press **Esc** to keep the previous value.
3. Choose **Create relationship**. Click the foreign key column in the draft and then the column it references. The target can belong to an existing table or a draft, including the same table. Press **Esc** to cancel. Select a draft relationship to change **ON DELETE** or remove the link.
4. Open **SQL preview** to inspect the `CREATE TABLE` statements in dependency order. The preview flags incomplete names, duplicates and cycles. Use **Copy SQL** to save the script or **Create tables** to run it. DB Hero refreshes the catalog and removes the created drafts.

| Draft and SQL preview | Foreign key |
| --- | --- |
| [![Editing the shipments draft alongside the generated SQL](screenshots/er-table-draft.png)](screenshots/er-table-draft.png) | [![Selecting the link from shipments to orders to inspect ON DELETE](screenshots/er-relationship.png)](screenshots/er-relationship.png) |

Use the [controls in the lower left of the canvas](screenshots/er-model.png) to show only keys, arrange tables, adjust zoom or fit the diagram in the available space. The [light theme example](screenshots/er-designer-light.png) shows the same draft with Russian labels.

Draft tables, links and their positions are stored with the diagram tab and restored together with the workspace. Keep the diagram open until creation finishes. The statements run one table at a time. If creation stops partway through, tables already created remain in the database. Refresh the catalog and check **SQL preview** before retrying. Recreate any missing links to those tables and verify their `ON DELETE` actions.

The diagram reads catalog metadata on demand. A tab keeps your layout and reloads the relationships when you reopen it. Each diagram has a limit of 120 tables, 8,192 columns and 4,096 relationships. If the catalog is larger, search for a table by its exact name or open it from **Objects** to see its immediate neighbors.

## PostgreSQL monitoring

Right-click the database in **Objects** and choose **Statistics**. Start with long transactions or waiting sessions. Click a counter to see the matching rows, inspect a process by PID or open the report SQL in a new console. Automatic refresh pauses while you read a report. Use **F5** for a fresh result.

DB Hero checks access to the [PostgreSQL statistics views](https://www.postgresql.org/docs/16/monitoring-stats.html). The dashboard labels the visible scope and limits the session list to your role unless it has access to all statistics. Refresh the catalog after a permission change. The menu item is hidden if both activity and database counters are unavailable.

![PostgreSQL dashboard with two long transactions and one session waiting for a lock](screenshots/postgres-statistics.png)

<details>
<summary><strong>Compare an index scan and a sequential scan with EXPLAIN</strong></summary>

The [indexed query](../dev/explain-index.sql) and the [sequential scan query](../dev/explain-scan.sql) calculate the same customer rankings on the [sample database](../dev/seed.sql). They differ in one expression.

```sql
WHERE c.id = o.customer_id
WHERE c.id + 0 = o.customer_id
```

On the sample database, the first version used `customers_pkey`. The second scanned `customers` for each of the 21 qualifying orders. Look under **Nested Loop → Limit** in the plan. With only three customers, the useful comparison is the scan type and loop count. Timings on this dataset tell you very little.

Choose **Plan → EXPLAIN** for an estimate. **Plan → EXPLAIN ANALYZE** asks for confirmation because it executes the statement, including any writes. Click a node to inspect it or copy the plan as JSON. If you type `EXPLAIN` or `EXPLAIN ANALYZE` and press **Ctrl+Enter**, PostgreSQL runs the command directly with your options and returns the plan in the grid.

</details>

## Connecting to a database

In **Objects**, click **+ Connection**, choose a driver and enter the connection details. **Test** checks the settings. **Connect** adds the connection to **Objects** once it succeeds. Cancelling the dialog, a failed connection attempt and the built-in demo leave the list unchanged.

- **Reconnect** by clicking the connection in **Objects**. After a restart, DB Hero lists your connections and waits for you to open one. It reads no credentials at startup.
- **Disconnect** from the connection’s context menu to close the session and keep the entry. Click the pencil beside a disconnected entry to edit it, then click **Connect** to apply the changes.
- **Remove a connection** with the trash icon beside a disconnected entry or **Remove connection** in an open connection’s context menu. Confirm to remove its settings and credentials from DB Hero. The database and its files stay intact.

Each SQL console opens a connection on its first run and keeps it until you disconnect or close the tab. Temporary tables, session settings and open transactions stay in that tab. A second console gets a separate connection.

**Run executes SQL with your database permissions.** This includes writes, schema changes and stored procedures. The grid's read-only setting only affects edits made in the grid.

If DB Hero interprets part of your SQL as a named parameter, choose **Run as written** to send it without substitutions.

If the server denies access to the table list after login, the console still opens. Use **Refresh catalog** in **Objects** to retry. PostgreSQL `COPY TO STDOUT` displays the output in the grid. The editor has no input stream for `COPY FROM STDIN`, so that command returns an error and leaves the session available for the next command.

| Driver | Connection | Catalog highlights |
| --- | --- | --- |
| PostgreSQL | Six SSL modes, custom CA, PEM or PKCS#12 client identity | Schemas, routines, types, sequences, extensions and plans |
| SQLite | Local file or the built-in demo | Tables, views, indexes, triggers, functions and modules |
| [DuckDB](#duckdb) | Open or create a local `.duckdb` file | Tables, views, indexes, constraints, sequences, functions and types |
| MariaDB and MySQL | Username and password, TLS, optional CA | Tables, views, routines, events and MariaDB sequences |
| SQL Server | SQL login over TCP/IP with optional TLS and CA. Windows also supports integrated authentication and local Shared Memory. | Schemas, routines, types, synonyms, sequences, object scripts and execution plans |
| ClickHouse | HTTP or HTTPS, optional CA | Tables, views, materialized views, keys, data skipping indexes, functions and types |
| Apache Cassandra | Native CQL, optional password authentication, TLS and custom CA | Keyspaces, tables, materialized views, partition and clustering keys, indexes, functions, aggregates and user-defined types |
| MongoDB | Direct connection, optional SCRAM authentication, TLS and custom CA | Collections, views, sampled fields, indexes and validators |
| Redis | ACL user, password-only or anonymous access, TLS and custom CA | Databases, keys, types, sizes, expiry times and value previews |

### Connection presets

Choose a preset under **Compatible** in the connection dialog. DB Hero fills in the default port and database, then connects through the driver shown below. Catalog and administration features depend on what the server supports and what your account can access.

| Driver | Presets |
| --- | --- |
| PostgreSQL | CockroachDB, Redshift, Greenplum, YugabyteDB |
| MySQL | TiDB, Aurora MySQL, SingleStore |
| Cassandra | ScyllaDB |
| MongoDB | Amazon DocumentDB |

### DuckDB

Choose **Connection → DuckDB**. Use **Browse** for an existing file or **Create database file…** to make a new one, then click **Connect**. DuckDB, Parquet and JSON support are bundled with DB Hero.

To preview a local Parquet file, replace the path with one on your machine and run this in a DuckDB console.

```sql
SELECT * FROM read_parquet('C:/data/events.parquet') LIMIT 10;
```

Consoles have separate transactions on the same file. You can browse tables and open ER diagrams. Use SQL to create tables and change rows. The table designer and grid editing are unavailable for DuckDB.

### ClickHouse

Choose **Connection → ClickHouse**. Enter the host without a URL scheme and use the server's HTTP interface. HTTPS defaults to port `8443`. For a local server with plain HTTP, select **disable** in **SSL / TLS** to switch to `8123`. A custom port stays in place. The database and username default to `default`.

Try this without creating a table.

```sql
SELECT number % 4 AS bucket, count() AS rows_in_bucket
FROM numbers(10000)
GROUP BY bucket
ORDER BY bucket;
```

Each console keeps its own current database, settings and temporary tables. Run `USE system` in one tab and `SELECT currentDatabase()` in another to check the scope. The grid is read-only. Use the console for `INSERT`, mutations and schema changes. The **Copy SQL** action in the JSON viewer generates `JSONExtractRaw` with one-based array positions.

### Cassandra

Choose **Connection → Cassandra** and enter a native CQL endpoint. The default port is `9042`. Set **Keyspace** to your application keyspace or leave it empty to start in `system`. Use **verify-full** with the server name and a trusted CA. If a local development node only accepts plain CQL, choose **disable**. Leave both credentials empty for anonymous access.

Open a **CQL** console and try these statements.

```sql
SELECT release_version, cluster_name, data_center FROM system.local;
SELECT keyspace_name FROM system_schema.keyspaces;
```

Open another console and run `USE` with a different keyspace. Each console keeps its own selection. You can open and save `.cql` scripts. The editor treats a batch ending in `APPLY BATCH` as one statement.

The grid uses the server's paging tokens. Filter by a partition key before sorting a clustering column. DB Hero leaves `ALLOW FILTERING` up to you. Use the console for writes and schema changes. The grid displays lists, maps, tuples and user-defined values as JSON. Maps with non-text keys use an array of key-value pairs.

### MongoDB

Choose **Connection → MongoDB**. Enter the server name and port (default `27017`). Set **Database** to the database you want to open and **Auth database** to the one where your user was created. It defaults to `admin`. For the [local lab](../dev/README.md#mongodb), use `127.0.0.1:27027`, database `shop` and TLS `disable`. For a TLS endpoint, select `verify-full` and supply the CA file if needed.

Open a collection to browse documents. The tree infers field types from up to 16 documents. The last column holds the complete document even when the fields differ between rows. Double-click it to read the JSON. Right-click a row to prepare an update or deletion by scalar `_id` or ObjectId. Review it in the console and run it explicitly.

```javascript
db.orders.find({status: "paid"}).sort({placed: -1}).limit(20);
db.orders.aggregate([
  {$unwind: "$items"},
  {$group: {_id: "$items.sku", units: {$sum: "$items.qty"}}},
  {$sort: {units: -1}}
]);
```

The editor accepts common shell calls, Extended JSON command documents and `db.runCommand({...})`. It can open and save `.js` files. Separate commands with semicolons. Use `use shop;` to switch databases in one tab. On a replica set, `session.startTransaction()`, `session.commitTransaction()` and `session.abortTransaction()` operate on that tab's session.

DB Hero connects to a single host. SRV discovery, automatic failover and general-purpose JavaScript execution are outside this release. Cancelling stops the client from reading more results. A write already sent to the server may still finish.

### Redis

Choose **Connection → Redis** and enter the host, port (usually `6379`) and database number (default `0`). For an ACL account, enter both username and password. Leave the username empty for password-only access or clear both fields for anonymous access. Use `verify-full` for TLS with host verification. A private CA can be supplied as a file.

Open **Keys** to browse the current database. Search matches a literal prefix. For each key, DB Hero shows the type, size and time to live when the server allows it. The size is measured in bytes for strings and in entries for collections. The browser uses `SCAN`, so a changing database can produce duplicate or missing entries during a scan.

Open a key to preview its value. Right-click it to prepare a full read, a write, an expiry change or a deletion in the console. Write commands wait for you to run them.

Run a command at the cursor or select several lines and press **Ctrl+Enter**. Try this in a test database.

```redis
SET dbhero:example "hello world" NX EX 60
GET dbhero:example
TTL dbhero:example
```

Each tab has its own connection. `SELECT`, `WATCH` and transactions stay in that tab. Cancelling a blocking command drops the connection. The next command reconnects to the database specified in the connection settings.

Export uses the captured reply, so exporting an `INCR` result won't increment the counter again. A single reply must fit in memory. Prefer `GETRANGE`, `LRANGE` and cursor-based commands for large values. DB Hero connects to one endpoint and doesn't route requests across a cluster or discover a primary through Sentinel.

### Find an object

In the SQLite demo, type `customer_i` in **Objects**. Click `customer_id` under `main.orders` to jump to that column in the table structure. Clear the search to return to the expanded tree.

The database icon beside the field selects prefix search. It sends the prefix to each open database and returns up to 64 matches per page, including tables, views, columns and routines. Click the icon to switch to a local filter that matches any part of a name already loaded in the tree. Neither mode opens other databases.

Expand a table for columns, keys, indexes, relationships and triggers. Refreshing the catalog keeps expanded branches in place. DB Hero cancels stale reads and makes room in the metadata cache by unloading older details. Click **Load structure** to fetch them again.

In the editor, type a table alias followed by a dot to see fields. Hover over a function to see its signature. When you type a call, the editor highlights the current argument. Press **Ctrl+Shift+Space** to see another overload. Double-click a routine in the tree to read its definition if your role can see it.

### SQL Server

Leave **Database** blank to use the login's default database. On Windows, choose **Windows** under **Authentication** to connect as the signed-in user. For a local instance without TCP/IP, choose **Shared memory** and enter `.` or `.\SQLEXPRESS`. This option requires Microsoft ODBC Driver 17 or 18 for SQL Server (x64).

Right-click a table, view or routine in **Objects** and choose **Open script in new console** to inspect its definition. DB Hero leaves the script in the editor for review. Your account needs access to the definition.

#### Execution plans

Select one batch in a SQL Server console, or leave the cursor in the query. Choose **Plan → Estimated plan** to inspect it without execution. **Plan → Actual plan** asks for confirmation, then runs the batch in the console session, including any writes. Omit `GO` and manual `SHOWPLAN` commands. Your login needs [SHOWPLAN permission](https://learn.microsoft.com/en-us/sql/relational-databases/performance/save-an-execution-plan-in-xml-format) on the databases the query references.

In **Graph**, follow the arrows from inputs on the right to the result on the left. Click an operator to inspect its object, row estimates and runtime counters. **Warnings** jumps to the next affected operator. Query-level warnings appear on the root. Drag the background to pan, scroll to zoom, or use **Fit diagram to window**.

Switch to **Tree** to compare operators in columns. Both views keep the selected operator. **XML** copies the source plan. **Result** returns to the previous result grid.

To inspect a saved plan, press **Ctrl+O** (**⌘O** on macOS) and choose a `.sqlplan` file in UTF-8 or UTF-16, up to 32 MiB. This works from the SQLite demo as well. The file opens in a read-only tab. DB Hero does not execute its SQL or include the plan in tab recovery.

### Choose a schema

In PostgreSQL, **Auto** shows the first schema on the server's search path. The menu shows the configured path and the order in which the server resolves names. Choose a schema for one console, or right-click a schema in **Objects** to create a console there. Browsing the tree leaves the current console unchanged.

The grid records the database, schema and time of execution. Changing schemas leaves the previous result intact. When the result fits on the first page, changing the page size reuses the saved rows. Larger results spill to a temporary file. Paging and exporting read that snapshot without executing the SQL again.

## Command palette

Press **Ctrl+K** or **Ctrl+Shift+P** (**⌘K** or **⌘⇧P** on macOS), or click the magnifying glass in the tab bar. Search by command name or keyword. For example, type `join` in the demo console to find **Query builder**, or `sqlplan` to open a saved SQL Server plan. Type several words to narrow the results.

Use **↑** and **↓** to select a command and **Enter** to run it. **Esc** closes the palette. Available commands depend on the active tab and connection. A running query adds a stop command, and an idle SQL Server console offers estimated and actual plans.

## Keyboard shortcuts

| Action | Shortcut |
| --- | --- |
| Open the command palette | Ctrl+K or Ctrl+Shift+P |
| Open a script or a saved SQL Server plan | Ctrl+O |
| New console in the active database | Ctrl+T |
| Reopen the last closed tab | Ctrl+Shift+T |
| Run selection or current statement | Ctrl+Enter |
| Run selection or the whole script | Ctrl+Shift+Enter |
| Add a row in a table | Insert |
| Edit the selected cell or row | F2 / Shift+F2 |
| Review pending table changes | Ctrl+S |
| Copy, cut, paste and select all | Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+A |
| Copy, cut and paste on Windows and Linux | Ctrl+Insert, Shift+Delete, Shift+Insert |
| Move to the start or end of the document (hold Shift to select) | Ctrl+Home / Ctrl+End on Windows and Linux, Cmd+↑ / Cmd+↓ on macOS |
| Stop the running query after closing any suggestions | Esc |
| Suggest names and SQL clauses | Ctrl+Space |
| Accept a suggestion | Tab |
| Show function arguments or cycle through overloads | Ctrl+Shift+Space |
| Format selection or document | Ctrl+Alt+L |
| Go to a table, column or routine | F12 or Ctrl+click |
| Search recent runs in this console | Ctrl+Alt+H |

On macOS use Command for the primary modifier. A script runs in the current console session. In SQL Server, put `GO` on its own line between batches. DB Hero stops submitting batches at the first error. The grid keeps the last 64 results from a run, with their original numbers. Click a diagnostic to jump to the reported position when the driver supplies one.

## Settings

Open **Settings** with the sliders next to **Objects**. Search in English or Russian.

- **General** controls how many recent runs each console keeps in memory.
- **Appearance** lets you preview light and dark themes, adjust panel and editor transparency independently and turn off blur or interface animations. On Linux, panels and the SQL editor are opaque by default, blur is off and animations are on. Upgrades keep your saved choices. To use the defaults, choose **Reset this section** in **Appearance**, then **Save**. The desktop compositor determines which background effects are visible.
- **Editor** controls font size, completion, diagnostics and SQL formatting.
- The four grid sections cover pagination, row spacing, grid lines, fonts, NULL and Boolean values, date and number formats, sorting and editing. Formatting affects the display. Editing and export use the original values.

Changes apply to all open connections and persist in `~/.config/dbhero/settings.json`. Existing tab names, SQL text and results stay as they are.

### Local files

Connection settings live in `~/.config/dbhero/databases.json`. Usernames and passwords go to Windows Credential Manager, macOS Keychain, or a Linux Secret Service provider.

DB Hero stores open tabs and up to 30 recently closed tabs per source in `~/.config/dbhero/workspaces/`. **SQL drafts are plain text.** Any secrets typed into a query will be in the draft too. Restoring a workspace doesn't run its SQL or reload result rows.
