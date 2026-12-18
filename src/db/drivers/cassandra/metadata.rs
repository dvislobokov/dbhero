use super::*;

fn lit(value: &str) -> String {
    Dialect::Cassandra.text_literal(value)
}

struct Each<const N: usize, F>(F);
impl<const N: usize, F: FnMut([String; N])> RowSink for Each<N, F> {
    fn columns(&mut self, names: Vec<String>) -> Result<()> {
        ensure!(names.len() == N, tr::cql_metadata());
        Ok(())
    }
    fn row(&mut self, cells: Vec<Cell>) -> Result<()> {
        let row: [Cell; N] = cells
            .try_into()
            .map_err(|_| anyhow::anyhow!(tr::cql_metadata()))?;
        (self.0)(row.map(|c| c.text));
        Ok(())
    }
}

fn column_key(kind: &str) -> u8 {
    match kind {
        "partition_key" => 0,
        "clustering" => 1,
        "static" => 2,
        _ => 3,
    }
}
fn args(list: &str) -> String {
    serde_json::from_str::<Vec<String>>(list)
        .map(|a| a.join(", "))
        .unwrap_or_default()
}

impl Client {
    fn each<const N: usize>(
        &self,
        sql: &str,
        cancel: &Cancel,
        apply: impl FnMut([String; N]),
    ) -> Result<()> {
        self.execute(sql, None, cancel, &mut Each::<N, _>(apply))
    }
    pub(super) fn query<const N: usize>(
        &self,
        sql: &str,
        cancel: &Cancel,
    ) -> Result<Vec<[String; N]>> {
        let mut rows = Vec::new();
        self.each(sql, cancel, |row| rows.push(row))?;
        Ok(rows)
    }

    pub(super) fn load_catalog(&self, ns: Namespace, cancel: &Cancel) -> Result<Catalog> {
        let schema = ns.database.clone();
        let db = lit(&schema);
        let mut catalog = Catalog {
            namespace: ns,
            schemas: vec![schema.clone()],
            ..Default::default()
        };
        for (relation, field, kind) in [
            ("tables", "table_name", "Tables"),
            ("views", "view_name", "Materialized views"),
        ] {
            self.each(
                &format!("SELECT {field} FROM system_schema.{relation} WHERE keyspace_name={db}"),
                cancel,
                |[name]| {
                    catalog.tables.push(Table {
                        schema: schema.clone(),
                        name,
                        view: kind != "Tables",
                        relation: kind,
                        ..Default::default()
                    });
                },
            )?;
        }
        catalog.tables.sort_by(|a, b| a.name.cmp(&b.name));
        if let Ok(rows) = self.query("SELECT keyspace_name FROM system_schema.keyspaces", cancel) {
            catalog.siblings = rows
                .into_iter()
                .map(|[name]| name)
                .filter(|n| n != &schema)
                .collect();
            catalog.siblings.sort();
        }
        cancel.check()?;
        Ok(catalog)
    }

    pub(super) fn definition(
        &self,
        object: &str,
        schema: &str,
        name: &str,
        cancel: &Cancel,
    ) -> Result<String> {
        let sql = format!("DESCRIBE {object} {}.{}", quote(schema), quote(name));
        let mut grid = Grid {
            limit: 64,
            ..Default::default()
        };
        self.execute(&sql, None, cancel, &mut grid)?;
        let col = grid
            .columns
            .iter()
            .position(|name| name == "create_statement")
            .context(tr::cql_metadata())?;
        Ok(grid
            .rows
            .iter()
            .filter_map(|row| row.get(col))
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    pub(super) fn table_details(&self, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
        let filter = format!("keyspace_name={} AND table_name={}", lit(schema), lit(name));
        let comment = self
            .query(
                &format!("SELECT comment FROM system_schema.tables WHERE {filter}"),
                cancel,
            )?
            .pop();
        let view = comment.is_none();
        let [comment]=match comment {
            Some(row)=>row,
            None=>self.query(&format!("SELECT comment FROM system_schema.views WHERE keyspace_name={} AND view_name={}",lit(schema),lit(name)),cancel)?
                .pop().context(tr::edit_refresh())?,
        };
        let mut table = Table {
            schema: schema.into(),
            name: name.into(),
            loaded: true,
            view,
            comment,
            relation: if view { "Materialized views" } else { "Tables" },
            ..Default::default()
        };
        let mut fields=self.query(&format!("SELECT column_name,type,kind,position,clustering_order FROM system_schema.columns WHERE {filter}"),cancel)?;
        fields.sort_by_key(|[_, _, kind, pos, _]| {
            (column_key(kind), pos.parse::<i32>().unwrap_or(-1))
        });
        let mut partition = Vec::new();
        let mut clustering = Vec::new();
        for [name, ty, kind, _, order] in fields {
            let primary = column_key(&kind) < 2;
            let detail = match kind.as_str() {
                "partition_key" => {
                    partition.push(quote(&name));
                    format!("{ty} · PARTITION KEY")
                }
                "clustering" => {
                    clustering.push(format!("{} {}", quote(&name), order.to_ascii_uppercase()));
                    format!("{ty} · CLUSTERING {}", order.to_ascii_uppercase())
                }
                "static" => format!("{ty} · STATIC"),
                _ => ty.clone(),
            };
            if primary {
                table.primary.push(name.clone());
            }
            table.add(COL, name.clone(), detail);
            table.fields.push(edit::Field {
                name,
                nullable: !primary,
                editor: edit::Editor::declared(&ty),
                ty,
                defaulted: false,
                generated: false,
            });
        }
        if !partition.is_empty() {
            table.add(KEY, "PARTITION KEY".into(), partition.join(", "));
        }
        if !clustering.is_empty() {
            table.add(KEY, "CLUSTERING".into(), clustering.join(", "));
        }
        if !view {
            self.each(
                &format!(
                    "SELECT index_name,kind,options FROM system_schema.indexes WHERE {filter}"
                ),
                cancel,
                |[index, kind, options]| {
                    table.add(IDX, index, format!("{kind} · {options}"));
                },
            )?;
        }
        // Server-side DESCRIBE is available since Cassandra 4.0.
        table.ddl = self
            .definition(
                if view { "MATERIALIZED VIEW" } else { "TABLE" },
                schema,
                name,
                cancel,
            )
            .unwrap_or_default();
        cancel.check()?;
        Ok(table)
    }

    fn symbols_in(
        &self,
        schema: &str,
        kind: Category,
        offset: usize,
        count: usize,
        cancel: &Cancel,
    ) -> Result<Vec<symbols::Symbol>> {
        let (table, fields, family) = match kind {
            Category::Functions => (
                "functions",
                "function_name,argument_types,return_type",
                symbols::Kind::Function,
            ),
            Category::Aggregates => (
                "aggregates",
                "aggregate_name,argument_types,return_type",
                symbols::Kind::Aggregate,
            ),
            Category::Types => (
                "types",
                "type_name,field_names,field_types",
                symbols::Kind::Type,
            ),
            _ => return Ok(Vec::new()),
        };
        let mut items = Vec::new();
        let mut seen = 0;
        self.each(
            &format!(
                "SELECT {fields} FROM system_schema.{table} WHERE keyspace_name={} LIMIT {}",
                lit(schema),
                offset.saturating_add(count)
            ),
            cancel,
            |[name, signature, result]| {
                seen += 1;
                if seen <= offset {
                    return;
                }
                let signature = args(&signature);
                let result = if kind == Category::Types {
                    args(&result)
                } else {
                    result
                };
                items.push(symbols::Symbol {
                    schema: schema.to_owned(),
                    name,
                    kind: family,
                    visible: true,
                    signature,
                    result,
                    description: String::new(),
                });
            },
        )?;
        Ok(items)
    }

    pub(super) fn categories(
        &self,
        schema: &str,
        kind: Category,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>> {
        Ok(self
            .symbols_in(
                schema,
                kind,
                offset.max(0) as usize,
                catalog::PAGE_SIZE + 1,
                cancel,
            )?
            .into_iter()
            .map(|s| (s.name, format!("({}) · {}", s.signature, s.result)))
            .collect())
    }

    pub(super) fn completions(&self) -> Result<Symbols> {
        let schema = &self.profile.options.database;
        let mut result = Symbols {
            path: vec![schema.clone()],
            items: vec![],
        };
        for kind in catalog::CASSANDRA {
            result
                .items
                .extend(self.symbols_in(schema, *kind, 0, 4096, &Cancel::default())?);
        }
        Ok(result)
    }

    pub(super) fn find(
        &self,
        prefix: &str,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<search::Hit>> {
        let schema = &self.profile.options.database;
        let needle = prefix.to_lowercase();
        let mut rows = Vec::new();
        let mut skip = offset.max(0) as usize;
        let mut add = |name: String, kind: &str, owner: String, detail: String| {
            if rows.len() > catalog::PAGE_SIZE || !name.to_lowercase().starts_with(&needle) {
                return;
            }
            if skip > 0 {
                skip -= 1;
                return;
            }
            rows.push([
                schema.clone(),
                name,
                kind.into(),
                owner,
                detail,
                String::new(),
            ]);
        };
        // Schema metadata is partitioned by keyspace. Never search application rows.
        for (table, field, kind) in [
            ("tables", "table_name", "t"),
            ("views", "view_name", "v"),
            ("functions", "function_name", "f"),
            ("aggregates", "aggregate_name", "a"),
        ] {
            self.each(
                &format!(
                    "SELECT {field} FROM system_schema.{table} WHERE keyspace_name={}",
                    lit(schema)
                ),
                cancel,
                |[name]| add(name, kind, String::new(), String::new()),
            )?;
        }
        self.each(&format!("SELECT table_name,column_name,type FROM system_schema.columns WHERE keyspace_name={}",lit(schema)),cancel,|[owner,name,ty]|add(name,"c",owner,ty))?;
        rows.into_iter().map(search::Hit::from_row).collect()
    }

    fn columns_for(&self, ids: &[TableId], limit: usize) -> Result<Vec<[String; 5]>> {
        let mut by_schema = BTreeMap::<_, Vec<_>>::new();
        for id in ids {
            by_schema.entry(&id.schema).or_default().push(lit(&id.name));
        }
        let mut out = Vec::new();
        for (schema, names) in by_schema {
            for group in names.chunks(64) {
                if out.len() >= limit {
                    return Ok(out);
                }
                let sql = format!(
                    "SELECT keyspace_name,table_name,column_name,type,kind FROM system_schema.columns WHERE keyspace_name={} AND table_name IN ({}) LIMIT {}",
                    lit(schema),
                    group.join(","),
                    limit - out.len()
                );
                out.extend(self.query::<5>(&sql, &Cancel::default())?);
            }
        }
        Ok(out)
    }
    pub(super) fn relation_columns(&self, tables: &[Relation]) -> Result<Vec<Columns>> {
        let ids = tables
            .iter()
            .map(|(s, t)| TableId::new(s, t))
            .collect::<Vec<_>>();
        let mut map = BTreeMap::<_, Columns>::new();
        for [schema, name, col, ty, _] in self.columns_for(&ids, 16384)? {
            map.entry((schema, name)).or_default().push((col, ty));
        }
        Ok(tables
            .iter()
            .map(|k| map.get(k).cloned().unwrap_or_default())
            .collect())
    }
    pub(super) fn graph(&self, ids: &[TableId]) -> Result<Metadata> {
        let mut result = Metadata::default();
        let columns = self.columns_for(ids, diagram::MAX_COLUMNS + 1)?;
        result.truncated = columns.len() > diagram::MAX_COLUMNS;
        for [schema, table, name, ty, kind] in columns.into_iter().take(diagram::MAX_COLUMNS) {
            let primary = column_key(&kind) < 2;
            result
                .tables
                .entry(TableId::new(schema, table))
                .or_default()
                .columns
                .push(diagram::Column {
                    name,
                    ty,
                    primary,
                    nullable: !primary,
                });
        }
        Ok(result)
    }
}
