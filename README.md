<h1 align="center"><img src="assets/app/title.png" width="44" height="44" alt="" align="absmiddle"> DB Hero</h1>

<p align="center">
  A native database client for Windows, Linux and macOS, built with Rust and <a href="https://www.gpui.rs/">GPUI</a>.<br>
  All connections share one window. Each SQL console has its own session.
</p>

<p align="center">
  <strong><a href="https://github.com/dvislobokov/dbhero/releases">Download</a></strong> &nbsp;·&nbsp;
  <a href="docs/guide.md#try-it-in-the-demo">Demo</a> &nbsp;·&nbsp;
  <a href="docs/guide.md">Guide</a> &nbsp;·&nbsp;
  <a href="build.md">Build</a>
</p>

<p align="center">
  <a href="docs/screenshots/workspace.png"><img src="docs/screenshots/workspace.png" width="720" alt="DB Hero with the SQLite object tree, a SQL console and customer revenue by city"></a>
</p>

## New in [0.1.9](docs/releases/0.1.9.md)

- **[DuckDB](docs/guide.md#duckdb)** — query local Parquet and JSON files without a server.
- **[Visual query builder](docs/guide.md#build-a-query)** — pick columns, follow foreign keys and preview the SQL.
- **[Test data generator](docs/guide.md#generate-test-data)** — generate up to 10,000 rows using existing keys, sequences and sample values.
- **[Model export](docs/guide.md#export-models)** — turn tables into Go, C#, Java, Kotlin, TypeScript, Rust, Python or Prisma models.

## Databases

<table>
  <tr>
    <td width="420"><a href="docs/guide.md#choose-a-schema"><img src="design/icons/postgresql.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;PostgreSQL</a></td>
    <td width="420"><a href="docs/guide.md#sql-server"><img src="design/icons/microsoftsqlserver.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;SQL&nbsp;Server</a></td>
  </tr>
  <tr>
    <td width="420"><a href="docs/guide.md#connecting-to-a-database"><img src="design/icons/mysql.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;MySQL</a></td>
    <td width="420"><a href="docs/guide.md#connecting-to-a-database"><img src="design/icons/mariadb.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;MariaDB</a></td>
  </tr>
  <tr>
    <td width="420"><a href="docs/guide.md#try-it-in-the-demo"><img src="design/icons/sqlite.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;SQLite</a></td>
    <td width="420"><a href="docs/guide.md#duckdb"><img src="design/icons/duckdb.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;DuckDB</a></td>
  </tr>
  <tr>
    <td width="420"><a href="docs/guide.md#clickhouse"><img src="design/icons/clickhouse.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;ClickHouse</a></td>
    <td width="420"><a href="docs/guide.md#cassandra"><img src="design/icons/cassandra.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;Cassandra</a></td>
  </tr>
  <tr>
    <td width="420"><a href="docs/guide.md#mongodb"><img src="design/icons/mongodb.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;MongoDB</a></td>
    <td width="420"><a href="docs/guide.md#redis"><img src="design/icons/redis.svg" width="26" height="26" alt="" align="absmiddle">&nbsp;&nbsp;Redis</a></td>
  </tr>
</table>

**[Nine new presets in 0.1.9](docs/guide.md#connection-presets)** use the PostgreSQL, MySQL, Cassandra and MongoDB drivers.

<img src="design/icons/cockroachdb.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;CockroachDB &nbsp; <img src="design/icons/redshift.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;Redshift &nbsp; <img src="design/icons/greenplum.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;Greenplum &nbsp; <img src="design/icons/yugabytedb.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;YugabyteDB<br>
<img src="design/icons/tidb.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;TiDB &nbsp; <img src="design/icons/aurora-mysql.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;Aurora&nbsp;MySQL &nbsp; <img src="design/icons/singlestore.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;SingleStore<br>
<img src="design/icons/scylladb.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;ScyllaDB &nbsp; <img src="design/icons/documentdb.svg" width="20" height="20" alt="" align="absmiddle">&nbsp;Amazon&nbsp;DocumentDB

## Features

- **[Consoles](docs/guide.md#keyboard-shortcuts)** — schema-aware completion, query history, pinned results and restored tabs.
- **[Data editor](docs/guide.md#edit-rows)** — edit rows, JSON and enums, review the SQL and commit a batch together.
- **[Schema tools](docs/guide.md#structure-and-access)** — design tables, preview DDL, manage roles and explore [ER diagrams](docs/guide.md#er-diagrams).
- **[Query analysis](docs/guide.md#postgresql-monitoring)** — inspect PostgreSQL and SQL Server plans and track PostgreSQL locks and long transactions.
- **[Export](docs/guide.md#work-with-results)** — save a page or the full result as CSV, JSON or Excel.

[Driver capabilities](docs/guide.md#connecting-to-a-database) · [Keyboard shortcuts](docs/guide.md#keyboard-shortcuts) · [Release notes](https://github.com/dvislobokov/dbhero/releases/tag/v0.1.9)
