use super::*;
use std::collections::{BTreeMap, BTreeSet};

const SAMPLE_SIZE: i32 = 16;
const MAX_FIELDS: usize = 256;

fn table(schema: &str, name: &str, view: bool) -> Table {
    Table {
        schema: schema.to_owned(),
        name: name.to_owned(),
        view,
        relation: if view { "Views" } else { "Collections" },
        ..Default::default()
    }
}

impl Client {
    fn collections(&self, cancel: &Cancel) -> Result<Vec<Table>> {
        let mut tables = Vec::new();
        self.stream(&self.database,
            doc!{"listCollections":1,"nameOnly":true,"authorizedCollections":true,"cursor":{"batchSize":128}},
            cancel, |item|{
                let name=item.get_str("name")?;
                tables.push(table(&self.database,name,item.get_str("type").ok()==Some("view")));
                Ok(())
            })?;
        tables.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(tables)
    }
    pub(super) fn load_catalog(&self, cancel: &Cancel) -> Result<Catalog> {
        let mut siblings = Vec::new();
        // Some managed services permit collection discovery only on the current database.
        let _ = self.stream(
            "admin",
            doc! {"listDatabases":1,"nameOnly":true,"authorizedDatabases":true},
            cancel,
            |item| {
                for db in item.get_array("databases")? {
                    if let Some(name) = db.as_document().and_then(|d| d.get_str("name").ok())
                        && name != self.database
                    {
                        siblings.push(name.to_owned());
                    }
                }
                Ok(())
            },
        );
        siblings.sort();
        Ok(Catalog {
            namespace: self.namespace(),
            schemas: vec![self.database.clone()],
            tables: self.collections(cancel)?,
            siblings,
            ..Default::default()
        })
    }
    pub(super) fn find(
        &self,
        prefix: &str,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<search::Hit>> {
        let needle = prefix.to_lowercase();
        self.collections(cancel)?
            .into_iter()
            .filter(|t| t.name.to_lowercase().starts_with(&needle))
            .skip(offset.max(0) as usize)
            .take(catalog::PAGE_SIZE + 1)
            .map(|t| {
                search::Hit::from_row([
                    t.schema,
                    t.name,
                    if t.view { "v" } else { "t" }.into(),
                    String::new(),
                    t.relation.into(),
                    String::new(),
                ])
            })
            .collect()
    }
    pub(super) fn sample(&self, schema: &str, name: &str, cancel: &Cancel) -> Result<Columns> {
        let mut fields: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
        self.stream(
            schema,
            // MongoDB implements views as aggregations, which reject singleBatch.
            doc! {"find":name,"filter":{},"limit":SAMPLE_SIZE},
            cancel,
            |doc| {
                for (k, v) in doc {
                    if fields.len() < MAX_FIELDS || fields.contains_key(&k) {
                        fields.entry(k).or_default().insert(value::typename(&v));
                    }
                }
                Ok(())
            },
        )?;
        Ok(fields
            .into_iter()
            .map(|(k, types)| (k, types.into_iter().collect::<Vec<_>>().join(" | ")))
            .collect())
    }

    pub(super) fn table_details(&self, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
        let mut info = None;
        let details = self.stream(
            schema,
            doc! {"listCollections":1,"filter":{"name":name},"cursor":{}},
            cancel,
            |doc| {
                info = Some(doc);
                Ok(())
            },
        );
        if let Err(e) = details {
            // A collection-level reader may be denied access to validators.
            cancel.check()?;
            if !permission_denied(&e) {
                return Err(e);
            }
            self.stream(
                schema,
                doc! {"listCollections":1,"filter":{"name":name},"nameOnly":true,
                "authorizedCollections":true,"cursor":{}},
                cancel,
                |doc| {
                    info = Some(doc);
                    Ok(())
                },
            )?;
        }
        let info = info.context(tr::edit_refresh())?;
        let view = info.get_str("type").ok() == Some("view");
        let mut result = table(schema, name, view);
        result.loaded = true;
        result.comment = tr::mongo_sample().to_owned();
        if let Ok(options) = info.get_document("options") {
            let mut cmd = doc! {"create":name};
            cmd.extend(options.clone());
            result.ddl = format!(
                "db.getSiblingDB({}).runCommand({});",
                serde_json::to_string(schema)?,
                serde_json::to_string_pretty(&Bson::Document(cmd).into_relaxed_extjson())?
            );
            if let Some(check) = options.get("validator") {
                result.add(
                    CHECK,
                    "validator".into(),
                    check.clone().into_relaxed_extjson().to_string(),
                );
            }
        }
        for (name, ty) in self.sample(schema, name, cancel)? {
            let key = name == "_id" && !view;
            result.add(COL, name.clone(), ty.clone());
            result.fields.push(edit::Field {
                name,
                ty,
                editor: edit::Editor::Plain,
                nullable: !key,
                generated: false,
                defaulted: key,
            });
        }
        if !view {
            result.primary.push("_id".to_owned());
            result.add(KEY, "_id".into(), "BSON".into());
            let indexes = self.stream(
                schema,
                doc! {"listIndexes":name,"cursor":{}},
                cancel,
                |mut idx| {
                    let label = idx.get_str("name")?.to_owned();
                    let key = idx.get_document("key")?.clone();
                    let detail = key
                        .iter()
                        .map(|(name, order)| format!("{name} {order}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    result.add(
                        IDX,
                        label.clone(),
                        if idx.get_bool("unique").unwrap_or(false) || label == "_id_" {
                            format!("UNIQUE · {detail}")
                        } else {
                            detail
                        },
                    );
                    if label != "_id_" && !result.ddl.is_empty() {
                        for key in ["v", "ns", "background", "buildUUID"] {
                            idx.remove(key);
                        }
                        let cmd = doc! {"createIndexes":name,"indexes":[idx]};
                        result.ddl.push_str(&format!(
                            "\n\ndb.getSiblingDB({}).runCommand({});",
                            serde_json::to_string(schema)?,
                            serde_json::to_string_pretty(
                                &Bson::Document(cmd).into_relaxed_extjson()
                            )?
                        ));
                    }
                    Ok(())
                },
            );
            if let Err(e) = indexes
                && !permission_denied(&e)
            {
                return Err(e);
            }
        }
        Ok(result)
    }

    pub(super) fn graph(&self, ids: &[TableId]) -> Result<Metadata> {
        let mut out = Metadata::default();
        let mut count = 0;
        for id in ids {
            let fields = self.sample(&id.schema, &id.name, &Cancel::default())?;
            let entry = out.tables.entry(id.clone()).or_default();
            for (name, ty) in fields {
                if count == diagram::MAX_COLUMNS {
                    out.truncated = true;
                    return Ok(out);
                }
                let primary = name == "_id";
                entry.columns.push(diagram::Column {
                    name,
                    ty,
                    primary,
                    nullable: !primary,
                });
                count += 1;
            }
        }
        Ok(out)
    }
}

fn permission_denied(err: &anyhow::Error) -> bool {
    err.downcast_ref::<mongodb::error::Error>().is_some_and(
        |err| matches!(err.kind.as_ref(),mongodb::error::ErrorKind::Command(cmd) if cmd.code==13),
    )
}
