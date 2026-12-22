//! Editable layer of an ER diagram: draft tables and relationships that are
//! shown next to the catalog graph and rendered to DDL by the engine.
use super::*;
use dbhero_editor::Dialect;
use dbhero_engine::create::{self, Design, ForeignKey, Key};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NodeRef {
    Catalog(TableId),
    Draft(u64),
}
impl Default for NodeRef {
    fn default() -> Self {
        Self::Catalog(TableId::default())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftColumn {
    pub name: String,
    pub ty: String,
    pub primary: bool,
    pub not_null: bool,
    pub identity: bool,
    pub default: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftTable {
    pub id: u64,
    pub schema: String,
    pub name: String,
    pub columns: Vec<DraftColumn>,
    pub pos: Option<Pt>,
}

/// A foreign key from a draft table to another draft or catalog table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftLink {
    pub id: u64,
    pub from: NodeRef,
    pub from_column: String,
    pub to: NodeRef,
    pub to_column: String,
    pub on_delete: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub tables: Vec<DraftTable>,
    pub links: Vec<DraftLink>,
    pub next_id: u64,
}
impl Draft {
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }
    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    pub fn table(&self, id: u64) -> Option<&DraftTable> {
        self.tables.iter().find(|t| t.id == id)
    }
    pub fn table_mut(&mut self, id: u64) -> Option<&mut DraftTable> {
        self.tables.iter_mut().find(|t| t.id == id)
    }
    pub fn remove_table(&mut self, id: u64) {
        self.tables.retain(|t| t.id != id);
        self.links
            .retain(|l| l.from != NodeRef::Draft(id) && l.to != NodeRef::Draft(id));
    }
    pub fn remove_link(&mut self, id: u64) {
        self.links.retain(|l| l.id != id);
    }
    /// Database-friendly type for the identity column of the dialect.
    pub fn integer_type(dialect: Dialect) -> &'static str {
        match dialect {
            Dialect::Pg => "integer",
            Dialect::Sqlite => "INTEGER",
            Dialect::Mysql | Dialect::Maria | Dialect::Ms => "INT",
            _ => "integer",
        }
    }
    /// The identity clause accepted by `create::Design` for the dialect.
    pub fn identity(dialect: Dialect) -> &'static str {
        match dialect {
            Dialect::Pg => "BY DEFAULT",
            Dialect::Mysql | Dialect::Maria => "AUTO_INCREMENT",
            Dialect::Sqlite => "AUTOINCREMENT",
            Dialect::Ms => "IDENTITY",
            _ => "",
        }
    }
    /// `ON DELETE` clauses accepted by the table designer for the dialect.
    pub fn on_delete_choices(dialect: Dialect) -> &'static [&'static str] {
        match dialect {
            Dialect::Mysql | Dialect::Maria => &["", "CASCADE", "SET NULL", "NO ACTION"],
            Dialect::Ms => &["", "NO ACTION", "CASCADE", "SET NULL", "SET DEFAULT"],
            _ => &[
                "",
                "NO ACTION",
                "CASCADE",
                "SET NULL",
                "SET DEFAULT",
                "RESTRICT",
            ],
        }
    }
    pub fn next_on_delete(dialect: Dialect, current: &str) -> &'static str {
        let choices = Self::on_delete_choices(dialect);
        let index = choices
            .iter()
            .position(|c| *c == current)
            .unwrap_or_default();
        choices[(index + 1) % choices.len()]
    }
    pub fn on_delete_label(value: &str) -> &str {
        if value.is_empty() { "NO ACTION" } else { value }
    }
}

#[derive(Debug)]
pub struct Built {
    pub sql: String,
    pub designs: Vec<(u64, Design)>,
}

/// Turn draft tables and links into `create::Design`s in dependency order
/// (referenced tables first). Any problem is reported as a user-facing text.
pub fn build(
    model: &Draft,
    dialect: Dialect,
    catalog: &Graph,
    existing: &[(String, String)],
) -> Result<Built, String> {
    if model.tables.is_empty() {
        return Err(tr::er_model_empty().to_owned());
    }
    for (i, t) in model.tables.iter().enumerate() {
        let schema = t.schema.trim();
        let name = t.name.trim();
        if name.is_empty() {
            return Err(tr::er_model_incomplete().to_owned());
        }
        if t.columns.is_empty() {
            return Err(tr::er_model_incomplete().to_owned());
        }
        for (j, c) in t.columns.iter().enumerate() {
            if c.name.trim().is_empty() || c.ty.trim().is_empty() {
                return Err(tr::er_model_incomplete().to_owned());
            }
            if t.columns[..j]
                .iter()
                .any(|other| other.name.trim().eq_ignore_ascii_case(c.name.trim()))
            {
                return Err(tr::er_model_dup_column(c.name.trim()).to_owned());
            }
        }
        if model.tables[..i].iter().any(|other| {
            other.schema.trim().eq_ignore_ascii_case(schema)
                && other.name.trim().eq_ignore_ascii_case(name)
        }) {
            return Err(tr::er_model_dup_draft(format!("{schema}.{name}")).to_owned());
        }
        if existing
            .iter()
            .any(|(s, table)| s.eq_ignore_ascii_case(schema) && table.eq_ignore_ascii_case(name))
        {
            return Err(tr::er_model_dup_table(format!("{schema}.{name}")).to_owned());
        }
    }
    for link in &model.links {
        let NodeRef::Draft(from) = link.from else {
            return Err(tr::er_link_from_draft().to_owned());
        };
        let Some(source) = model.table(from) else {
            return Err(tr::er_model_missing_table(format!("#{from}")).to_owned());
        };
        if !source
            .columns
            .iter()
            .any(|c| c.name.trim() == link.from_column)
        {
            return Err(tr::er_model_missing_column(&link.from_column).to_owned());
        }
        let target = match &link.to {
            NodeRef::Draft(id) => {
                let Some(table) = model.table(*id) else {
                    return Err(tr::er_model_missing_table(&link.to_column).to_owned());
                };
                table
                    .columns
                    .iter()
                    .any(|c| c.name.trim() == link.to_column)
            }
            NodeRef::Catalog(id) => match catalog.nodes.iter().find(|n| &n.id == id) {
                Some(node) => node.columns.iter().any(|c| c.name == link.to_column),
                None => {
                    return Err(
                        tr::er_model_missing_table(format!("{}.{}", id.schema, id.name)).to_owned(),
                    );
                }
            },
        };
        if !target {
            return Err(tr::er_model_missing_column(&link.to_column).to_owned());
        }
    }
    let order = order(model)?;
    let mut designs = Vec::with_capacity(model.tables.len());
    let mut statements = Vec::with_capacity(model.tables.len());
    for &index in &order {
        let t = &model.tables[index];
        let design = design_for(t, model, dialect);
        let sql = design.sql().map_err(|e| format!("{e:#}"))?;
        statements.push(sql);
        designs.push((t.id, design));
    }
    Ok(Built {
        sql: statements.join("\n\n"),
        designs,
    })
}

fn design_for(t: &DraftTable, model: &Draft, dialect: Dialect) -> Design {
    let columns = t
        .columns
        .iter()
        .map(|c| create::Column {
            name: c.name.trim().to_owned(),
            data_type: c.ty.trim().to_owned(),
            not_null: c.not_null || c.primary,
            default: c.default.trim().to_owned(),
            identity: if c.identity {
                Draft::identity(dialect).to_owned()
            } else {
                String::new()
            },
            ..Default::default()
        })
        .collect();
    let primary: Vec<String> = t
        .columns
        .iter()
        .filter(|c| c.primary)
        .map(|c| c.name.trim().to_owned())
        .collect();
    let keys = if primary.is_empty() {
        Vec::new()
    } else {
        vec![Key {
            primary: true,
            columns: primary,
            ..Default::default()
        }]
    };
    let foreign_keys = model
        .links
        .iter()
        .filter(|l| l.from == NodeRef::Draft(t.id))
        .map(|l| {
            let (ref_schema, ref_table) = match &l.to {
                NodeRef::Draft(id) => match model.table(*id) {
                    Some(target) => (
                        target.schema.trim().to_owned(),
                        target.name.trim().to_owned(),
                    ),
                    None => (t.schema.clone(), String::new()),
                },
                NodeRef::Catalog(id) => (id.schema.clone(), id.name.clone()),
            };
            ForeignKey {
                columns: vec![l.from_column.clone()],
                ref_schema,
                ref_table,
                ref_columns: vec![l.to_column.clone()],
                on_delete: l.on_delete.clone(),
                ..Default::default()
            }
        })
        .collect();
    Design {
        dialect,
        schema: t.schema.trim().to_owned(),
        name: t.name.trim().to_owned(),
        columns,
        keys,
        foreign_keys,
        ..Default::default()
    }
}

/// Topological order of draft tables: a table referenced by a foreign key is
/// created before the table that refers to it. Cycles are rejected because a
/// single script cannot create inline references in both directions.
fn order(model: &Draft) -> Result<Vec<usize>, String> {
    let n = model.tables.len();
    let index = |id: u64| model.tables.iter().position(|t| t.id == id);
    // `waiting[child]` = number of draft parents that must be created first.
    let mut waiting = vec![0usize; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    for link in &model.links {
        let (NodeRef::Draft(from), NodeRef::Draft(to)) = (&link.from, &link.to) else {
            continue;
        };
        if from == to {
            continue;
        }
        let (Some(child), Some(parent)) = (index(*from), index(*to)) else {
            continue;
        };
        children[parent].push(child);
        waiting[child] += 1;
    }
    let mut ready: Vec<usize> = (0..n).filter(|&i| waiting[i] == 0).collect();
    ready.reverse();
    let mut order = Vec::with_capacity(n);
    while let Some(i) = ready.pop() {
        order.push(i);
        for &child in &children[i] {
            waiting[child] -= 1;
            if waiting[child] == 0 {
                ready.push(child);
            }
        }
    }
    if order.len() != n {
        return Err(tr::er_model_cycle().to_owned());
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::{Draft, DraftColumn, DraftLink, DraftTable, NodeRef, build};
    use crate::diagram::{Graph, SavedDiagram};
    use dbhero_editor::Dialect;

    fn column(name: &str, primary: bool) -> DraftColumn {
        DraftColumn {
            name: name.into(),
            ty: "int".into(),
            primary,
            not_null: primary,
            ..Default::default()
        }
    }

    fn model() -> Draft {
        Draft {
            tables: vec![
                DraftTable {
                    id: 1,
                    schema: "main".into(),
                    name: "orders".into(),
                    columns: vec![column("id", true), column("user_id", false)],
                    pos: Some((10., 20.)),
                },
                DraftTable {
                    id: 2,
                    schema: "main".into(),
                    name: "users".into(),
                    columns: vec![column("id", true)],
                    pos: Some((0., 0.)),
                },
            ],
            links: vec![DraftLink {
                id: 3,
                from: NodeRef::Draft(1),
                from_column: "user_id".into(),
                to: NodeRef::Draft(2),
                to_column: "id".into(),
                on_delete: "CASCADE".into(),
            }],
            next_id: 3,
        }
    }

    #[test]
    fn builds_referenced_tables_first_with_foreign_keys() {
        let built = build(&model(), Dialect::Sqlite, &Graph::default(), &[]).unwrap();
        let users = built.sql.find(r#"CREATE TABLE "main"."users""#).unwrap();
        let orders = built.sql.find(r#"CREATE TABLE "main"."orders""#).unwrap();
        assert!(users < orders);
        assert!(
            built
                .sql
                .contains(r#"FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE"#)
        );
        assert_eq!(
            built.designs.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [2, 1]
        );
    }

    #[test]
    fn rejects_missing_parts_duplicates_and_cycles() {
        let mut m = model();
        m.tables[0].name = "users".into();
        assert!(
            build(&m, Dialect::Sqlite, &Graph::default(), &[])
                .unwrap_err()
                .contains("users")
        );

        let mut m = model();
        m.tables[0].name = "".into();
        assert!(build(&m, Dialect::Sqlite, &Graph::default(), &[]).is_err());

        let mut m = model();
        m.links.push(DraftLink {
            id: 4,
            from: NodeRef::Draft(2),
            from_column: "id".into(),
            to: NodeRef::Draft(1),
            to_column: "id".into(),
            ..Default::default()
        });
        assert!(build(&m, Dialect::Sqlite, &Graph::default(), &[]).is_err());

        let existing = vec![("main".to_string(), "users".to_string())];
        assert!(build(&model(), Dialect::Sqlite, &Graph::default(), &existing).is_err());
    }

    #[test]
    fn removes_links_with_their_draft_table() {
        let mut m = model();
        m.remove_table(2);
        assert_eq!(m.tables.len(), 1);
        assert!(m.links.is_empty());
    }

    #[test]
    fn saved_model_roundtrips_and_old_layouts_still_load() {
        let state = SavedDiagram {
            draft: model(),
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        let restored: SavedDiagram = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.draft, state.draft);
        let old: SavedDiagram = serde_json::from_str(r#"{"scope":"Database"}"#).unwrap();
        assert!(old.draft.is_empty());
    }

    #[test]
    fn on_delete_options_follow_the_dialect() {
        assert_eq!(Draft::next_on_delete(Dialect::Mysql, ""), "CASCADE");
        let choices = Draft::on_delete_choices(Dialect::Sqlite);
        assert!(choices.contains(&"RESTRICT") && choices.contains(&"SET DEFAULT"));
        assert!(!Draft::on_delete_choices(Dialect::Ms).contains(&"RESTRICT"));
        assert_eq!(Draft::on_delete_label(""), "NO ACTION");
    }
}
