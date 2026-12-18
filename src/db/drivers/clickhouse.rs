//! ClickHouse HTTP(S). Only system tables are scanned during discovery. Table
//! pages use a separate read-only request. The console owns an HTTP session
//! and feeds typed rows directly into the shared spill-to-disk result store.
use super::*;
use crate::editor::context;
use http::{Request, Transport};
use std::collections::BTreeMap;

mod http;
#[cfg(test)]
mod tests;

pub(super) struct Client {
    profile: Arc<Profile>,
    io: Transport,
}

#[derive(Default)]
struct Rows<const N: usize>(Vec<[String; N]>);
impl<const N: usize> RowSink for Rows<N> {
    fn columns(&mut self, names: Vec<String>) -> Result<()> {
        ensure!(names.len() == N, tr::clickhouse_invalid_response());
        Ok(())
    }
    fn row(&mut self, cells: Vec<Cell>) -> Result<()> {
        let row: [Cell; N] = cells
            .try_into()
            .map_err(|_| anyhow::anyhow!(tr::clickhouse_invalid_response()))?;
        self.0.push(row.map(|c| c.text));
        Ok(())
    }
}

fn literal(value: &str) -> String {
    Dialect::ClickHouse.text_literal(value)
}
fn relation(engine: &str) -> &'static str {
    match engine {
        "MaterializedView" => "Materialized views",
        "View" | "LiveView" | "WindowView" => "Views",
        _ => "Tables",
    }
}

impl Client {
    pub fn new(profile: Arc<Profile>) -> Result<Self> {
        Ok(Self {
            io: Transport::new(&profile)?,
            profile,
        })
    }

    fn query<const N: usize>(&mut self, sql: &str, cancel: &Cancel) -> Result<Vec<[String; N]>> {
        let mut rows = Rows::default();
        self.io
            .execute(&self.profile, sql, Request::Metadata, cancel, &mut rows)?;
        Ok(rows.0)
    }

    fn identify(&mut self, mode: Request, cancel: &Cancel) -> Result<(String, Namespace)> {
        let mut rows = Rows::<2>::default();
        self.io.execute(
            &self.profile,
            "SELECT version(), currentDatabase()",
            mode,
            cancel,
            &mut rows,
        )?;
        let [version, db] = rows.0.pop().context(tr::clickhouse_invalid_response())?;
        ensure!(
            !version.is_empty() && !db.is_empty(),
            tr::clickhouse_invalid_response()
        );
        Ok((version, Namespace::fixed(db.clone(), db)))
    }

    fn table_columns(&mut self, ids: &[TableId], limit: usize) -> Result<Vec<[String; 5]>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let targets = ids
            .iter()
            .map(|id| format!("({}, {})", literal(&id.schema), literal(&id.name)))
            .collect::<Vec<_>>()
            .join(", ");
        self.query(
            &format!(
                "SELECT database, table, name, type, is_in_primary_key FROM system.columns
             WHERE (database, table) IN ({targets})
             ORDER BY database, table, position LIMIT {limit}"
            ),
            &Cancel::default(),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.io.close(&self.profile);
    }
}

impl Connection for Client {
    fn check(&mut self) -> Result<String> {
        let (version, ns) = self.identify(Request::Metadata, &Cancel::default())?;
        ensure!(
            ns.database == self.profile.options.database,
            tr::context_changed()
        );
        Ok(format!("ClickHouse {version} · {}", ns.database))
    }
    fn catalog(&mut self, cancel: &Cancel) -> Result<Catalog> {
        let (_, ns) = self.identify(Request::Metadata, cancel)?;
        ensure!(
            ns.database == self.profile.options.database,
            tr::context_changed()
        );
        let mut catalog = Catalog {
            schemas: vec![ns.database.clone()],
            namespace: ns,
            ..Default::default()
        };
        let rows = self
            .query(
                "SELECT name, engine FROM system.tables
             WHERE database = currentDatabase() AND is_temporary = 0 ORDER BY name",
                cancel,
            )
            .map_err(|e| e.context(CatalogUnavailable(catalog.namespace.clone())))?;
        for [name, engine] in rows {
            let relation = relation(&engine);
            catalog.tables.push(Table {
                schema: catalog.namespace.database.clone(),
                name,
                view: relation != "Tables",
                relation,
                ..Default::default()
            });
        }
        // A user with restricted metadata access can still work in this database.
        if let Ok(rows) = self.query(
            "SELECT name FROM system.databases WHERE name != currentDatabase() ORDER BY name",
            cancel,
        ) {
            catalog.siblings = rows.into_iter().map(|[name]| name).collect();
        }
        cancel.check()?;
        Ok(catalog)
    }
    fn describe(&mut self, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
        let db = literal(schema);
        let table = literal(name);
        let [engine, ddl, comment, primary, sorting, partition, sampling] = self.query(&format!(
            "SELECT engine, create_table_query, comment, primary_key, sorting_key, partition_key, sampling_key
             FROM system.tables WHERE database = {db} AND name = {table}"), cancel)?
            .pop().context(tr::edit_refresh())?;
        let relation = relation(&engine);
        let mut t = Table {
            schema: schema.into(),
            name: name.into(),
            ddl,
            comment,
            loaded: true,
            view: relation != "Tables",
            relation,
            ..Default::default()
        };
        for [name, ty, kind, expr, key, comment] in self.query(
            &format!(
                "SELECT name, type, default_kind, default_expression, is_in_primary_key, comment
             FROM system.columns WHERE database = {db} AND table = {table} ORDER BY position"
            ),
            cancel,
        )? {
            let mut detail = ty.clone();
            if key == "1" {
                t.primary.push(name.clone());
                detail.push_str(" · PK");
            }
            if !kind.is_empty() {
                detail.push_str(&format!(" · {kind} {expr}"));
            }
            if !comment.is_empty() {
                detail.push_str(&format!(" · {comment}"));
            }
            t.add(COL, name.clone(), detail);
            t.fields.push(edit::Field {
                name,
                nullable: ty.contains("Nullable("),
                editor: edit::Editor::declared(&ty),
                ty,
                defaulted: !kind.is_empty(),
                generated: matches!(kind.as_str(), "ALIAS" | "MATERIALIZED" | "EPHEMERAL"),
            });
        }
        for (name, value) in [
            ("PRIMARY KEY", primary),
            ("ORDER BY", sorting),
            ("PARTITION BY", partition),
            ("SAMPLE BY", sampling),
        ] {
            if !value.is_empty() {
                t.add(KEY, name.into(), value);
            }
        }
        if engine.ends_with("MergeTree")
            && let Ok(rows) = self.query(
                &format!(
                    "SELECT name, expr, type_full, granularity FROM system.data_skipping_indices
             WHERE database = {db} AND table = {table} ORDER BY name"
                ),
                cancel,
            )
        {
            for [name, expr, ty, granularity] in rows {
                t.add(
                    IDX,
                    name,
                    format!("{expr} TYPE {ty} GRANULARITY {granularity}"),
                );
            }
        }
        cancel.check()?;
        Ok(t)
    }
    fn objects(
        &mut self,
        _schema: &str,
        kind: Category,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>> {
        let query = match kind {
            Category::Functions => {
                "SELECT name, alias_to FROM system.functions WHERE is_aggregate = 0"
            }
            Category::Aggregates => {
                "SELECT name, alias_to FROM system.functions WHERE is_aggregate = 1"
            }
            Category::Types => "SELECT name, alias_to FROM system.data_type_families",
            _ => return Ok(Vec::new()),
        };
        Ok(self
            .query(
                &format!(
                    "{query} ORDER BY name LIMIT {} OFFSET {offset}",
                    catalog::PAGE_SIZE + 1
                ),
                cancel,
            )?
            .into_iter()
            .map(|[name, alias]| (name, alias))
            .collect())
    }

    fn search(&mut self, prefix: &str, offset: i64, cancel: &Cancel) -> Result<Vec<search::Hit>> {
        let needle = literal(prefix);
        let sql = format!(
            "SELECT * FROM (
             SELECT database, name, if(endsWith(engine, 'View'), 'v', 't') AS kind, '' AS owner, engine, ''
               FROM system.tables WHERE database = currentDatabase() AND startsWith(lowerUTF8(name), lowerUTF8({needle}))
             UNION ALL
             SELECT database, name, 'c', table, type, ''
               FROM system.columns WHERE database = currentDatabase() AND startsWith(lowerUTF8(name), lowerUTF8({needle}))
             UNION ALL
             SELECT currentDatabase(), name, if(is_aggregate, 'a', 'f'), '', alias_to, ''
               FROM system.functions WHERE startsWith(lowerUTF8(name), lowerUTF8({needle}))
             ) ORDER BY name, kind, owner LIMIT {} OFFSET {offset}", catalog::PAGE_SIZE+1
        );
        self.query(&sql, cancel)?
            .into_iter()
            .map(search::Hit::from_row)
            .collect()
    }
    fn symbols(&mut self) -> Result<Symbols> {
        let schema = self.profile.options.database.clone();
        let mut out = Symbols {
            path: vec![schema.clone()],
            items: Vec::new(),
        };
        let cancel = Cancel::default();
        let functions = self
            .query(
                "SELECT name, if(is_aggregate, 'a', 'f'), leftUTF8(syntax, 256),
                    if(empty(description),alias_to,leftUTF8(description, 384)) FROM system.functions
             UNION ALL SELECT name, 't', '', alias_to FROM system.data_type_families LIMIT 16384",
                &cancel,
            )
            .or_else(|_| {
                self.query(
                    "SELECT name, if(is_aggregate, 'a', 'f'), '', alias_to FROM system.functions
             UNION ALL SELECT name, 't', '', alias_to FROM system.data_type_families LIMIT 16384",
                    &cancel,
                )
            })?;
        for [name, family, syntax, description] in functions {
            let kind = match family.as_str() {
                "f" => symbols::Kind::Function,
                "a" => symbols::Kind::Aggregate,
                _ => symbols::Kind::Type,
            };
            let signature = syntax
                .lines()
                .next()
                .and_then(|line| line.split_once('('))
                .and_then(|(_, args)| args.trim().strip_suffix(')'))
                .unwrap_or(if family == "t" { "" } else { "…" })
                .to_owned();
            out.items.push(symbols::Symbol {
                schema: schema.clone(),
                name,
                kind,
                visible: true,
                signature,
                result: String::new(),
                description,
            });
        }
        Ok(out)
    }
    fn routine_definition(&mut self, _schema: &str, name: &str) -> Result<String> {
        let filter = format!("FROM system.functions WHERE name = {}", literal(name));
        let cancel = Cancel::default();
        let rows = self
            .query::<3>(
                &format!("SELECT create_query, syntax, description {filter}"),
                &cancel,
            )
            .or_else(|_| {
                self.query(
                    &format!("SELECT create_query, '', alias_to {filter}"),
                    &cancel,
                )
            })?;
        Ok(rows
            .into_iter()
            .flatten()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }
    fn columns(&mut self, tables: &[Relation]) -> Result<Vec<Columns>> {
        let ids = tables
            .iter()
            .map(|(s, n)| TableId::new(s, n))
            .collect::<Vec<_>>();
        let mut columns = BTreeMap::<_, Columns>::new();
        for [schema, name, column, ty, _] in self.table_columns(&ids, 16384)? {
            columns
                .entry((schema, name))
                .or_default()
                .push((column, ty));
        }
        Ok(tables
            .iter()
            .map(|id| columns.get(id).cloned().unwrap_or_default())
            .collect())
    }
    fn diagram(&mut self, ids: &[TableId]) -> Result<Metadata> {
        let mut data = Metadata::default();
        let mut rows = self.table_columns(ids, diagram::MAX_COLUMNS + 1)?;
        data.truncated = rows.len() > diagram::MAX_COLUMNS;
        rows.truncate(diagram::MAX_COLUMNS);
        for [schema, table, name, ty, primary] in rows {
            data.tables
                .entry(TableId::new(schema, table))
                .or_default()
                .columns
                .push(diagram::Column {
                    name,
                    nullable: ty.contains("Nullable("),
                    ty,
                    primary: primary == "1",
                });
        }
        Ok(data)
    }

    fn scan(
        &mut self,
        read: &Read,
        preview: bool,
        cancel: &Cancel,
        sink: &mut dyn RowSink,
    ) -> Result<Namespace> {
        let db = self.profile.options.database.clone();
        let ns = Namespace::fixed(db.clone(), db);
        ns.check(read)?;
        ensure!(
            read.browse.is_some() && read.text().starts_with("SELECT * FROM "),
            tr::blocked_sql()
        );
        let sql = if preview {
            format!(
                "{}\nLIMIT {} OFFSET {}",
                read.text(),
                read.limit + 1,
                read.offset
            )
        } else {
            read.text().to_owned()
        };
        self.io
            .execute(&self.profile, &sql, Request::Browse, cancel, sink)?;
        Ok(ns)
    }

    fn start_session(&mut self) -> Result<Namespace> {
        // The HTTP database parameter only affects a single request. USE
        // changes the session context. Verify it in a second request before
        // sending any user SQL, even when the first statement is a write.
        let cancel = Cancel::default();
        let database = Dialect::ClickHouse.ident(&self.profile.options.database, true);
        self.io.execute(
            &self.profile,
            &format!("USE {database}"),
            Request::Start,
            &cancel,
            &mut Grid::default(),
        )?;
        let (_, ns) = self.identify(Request::Metadata, &cancel)?;
        ensure!(
            ns.database == self.profile.options.database,
            tr::context_changed()
        );
        Ok(ns)
    }
    fn closed(&self) -> bool {
        self.io.closed
    }
    fn run(
        &mut self,
        read: &Read,
        cancel: &Cancel,
        out: &mut Results,
        status: &mut Status,
    ) -> Result<()> {
        let sql = &read.sql;
        let mut segments = context::segments(sql, Dialect::ClickHouse);
        // Keep a single statement intact, including inline INSERT payloads.
        if segments.len() <= 1 {
            segments.clear();
            segments.push(0..sql.len());
        }
        for span in segments {
            let statement = &sql[span];
            self.io
                .execute(&self.profile, statement, Request::User, cancel, out)?;
            if context::tokenize(statement, 0, Dialect::ClickHouse, true)
                .is_some_and(|tokens| tokens.first().is_some_and(|t| t.key == "USE"))
            {
                let (_, ns) = self.identify(Request::Metadata, cancel)?;
                status.namespace = ns.clone();
                out.namespace = ns;
            }
        }
        Ok(())
    }
}
