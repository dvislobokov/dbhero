//! A diagram holds catalog metadata, never table data or connection credentials.
use super::Source;
use anyhow::Result;
use dbhero_core::Dialect;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[cfg(feature = "duckdb")]
mod duck;
mod pg;
mod sqlite;
#[cfg(test)]
mod tests;

pub const MAX_TABLES: usize = 120;
pub const MAX_COLUMNS: usize = 8192;
pub const MAX_LINKS: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TableId {
    pub schema: String,
    pub name: String,
}
impl TableId {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            name: name.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    #[default]
    Database,
    Schema(String),
    Table(TableId),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub ty: String,
    pub primary: bool,
    pub nullable: bool,
}

#[derive(Debug, Default)]
pub struct Definition {
    pub columns: Vec<Column>,
    /// Unconditional unique keys, excluding the primary key.
    pub unique: Vec<Vec<String>>,
}

#[derive(Debug, Default)]
pub struct Reference {
    pub name: String,
    pub from: TableId,
    pub to: TableId,
    /// Ordered (referencing column, referenced column) pairs.
    pub columns: Vec<(String, String)>,
}

#[derive(Debug, Default)]
pub struct Metadata {
    pub tables: BTreeMap<TableId, Definition>,
    pub links: Vec<Reference>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    pub id: TableId,
    pub columns: Vec<Column>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edge {
    pub name: String,
    /// Indices into Graph::nodes. The referencing side comes first.
    pub from: usize,
    pub to: usize,
    pub columns: Vec<(String, String)>,
    pub unique: bool,
    pub optional: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub truncated: bool,
}

// Quote both schema and table, even when they match the current search path.
// Self joins always require two distinct aliases.
pub fn join_sql(dialect: Dialect, graph: &Graph, edge: &Edge, statement: bool) -> String {
    let ident = |value: &str| dialect.ident(value, true);
    let table = |i: usize| {
        let id = &graph.nodes[i].id;
        format!("{}.{}", ident(&id.schema), ident(&id.name))
    };
    let (from, to) = (table(edge.from), table(edge.to));
    let (lhs, rhs) = if statement || edge.from == edge.to {
        ("child_row", "parent_row")
    } else {
        (from.as_str(), to.as_str())
    };
    let condition = edge
        .columns
        .iter()
        .map(|(a, b)| format!("{lhs}.{} = {rhs}.{}", ident(a), ident(b)))
        .collect::<Vec<_>>()
        .join(if statement { "\n AND " } else { " AND " });
    if statement {
        let join = if edge.optional { "LEFT JOIN" } else { "JOIN" };
        format!(
            "SELECT {lhs}.*, {rhs}.*\nFROM {from} AS {lhs}\n{join} {to} AS {rhs}\n  ON {condition};"
        )
    } else {
        condition
    }
}

/// The tree is an allow-list, not a second catalog to scan. In particular a
/// user opening a single table must be able to reach it past the database cap.
pub fn load(source: &Source, scope: &Scope, available: &[TableId]) -> Result<Graph> {
    crate::logging::operation(
        source,
        "diagram",
        || {
            let sqlite = matches!(source, Source::Demo(_) | Source::File(_));
            let mut selected = Selection::new(scope, available, sqlite);
            if selected.ids.is_empty() {
                return Ok(Graph::default());
            }
            let metadata = match source {
                Source::Demo(_) | Source::File(_) => {
                    sqlite::read(source, &mut selected, available)?
                }
                #[cfg(feature = "duckdb")]
                Source::DuckDb(path) => duck::read(path, &mut selected, available)?,
                Source::Postgres(_) => pg::read(source, &mut selected, available)?,
                Source::Driver(p) => p.connect()?.diagram(&selected.ids)?,
                Source::Server(profile) => {
                    let first = profile.diagram_metadata(&selected.ids)?;
                    if let Some(root) = selected.root()
                        && first.tables.contains_key(root)
                    {
                        let peers = first
                            .links
                            .iter()
                            .filter_map(|link| {
                                if &link.from == root {
                                    Some(link.to.clone())
                                } else if &link.to == root {
                                    Some(link.from.clone())
                                } else {
                                    None
                                }
                            })
                            .collect();
                        selected.truncated |= first.truncated;
                        selected.expand(available, peers, false);
                    }
                    if selected.focused && selected.ids.len() > 1 {
                        profile.diagram_metadata(&selected.ids)?
                    } else {
                        first
                    }
                }
            };
            Ok(selected.graph(metadata))
        },
        |graph| graph.nodes.len(),
    )
}

#[derive(Default)]
struct Selection {
    ids: Vec<TableId>,
    focused: bool,
    truncated: bool,
    // MATCH FULL allows a missing reference only if every member can be NULL.
    match_full: BTreeMap<TableId, BTreeSet<String>>,
}

impl Selection {
    fn new(scope: &Scope, available: &[TableId], sqlite: bool) -> Self {
        let mut selected = Self::default();
        let same = |a: &str, b: &str| a == b || sqlite && a.eq_ignore_ascii_case(b);
        let mut allowed = available.iter().filter(|id| !sqlite || id.schema == "main");
        if let Scope::Table(root) = scope {
            selected.focused = true;
            if let Some(id) =
                allowed.find(|id| same(&id.schema, &root.schema) && same(&id.name, &root.name))
            {
                selected.ids.push(id.clone());
            }
        } else {
            selected.take(
                allowed.filter(|id| !matches!(scope, Scope::Schema(ns) if !same(ns, &id.schema))),
            );
        }
        selected
    }

    fn root(&self) -> Option<&TableId> {
        self.ids.first().filter(|_| self.focused)
    }

    fn expand(&mut self, available: &[TableId], peers: BTreeSet<TableId>, sqlite: bool) {
        let root = self.ids[0].clone();
        self.take(available.iter().filter(|id| {
            *id != &root
                && if sqlite {
                    id.schema == "main"
                        && peers.contains(&TableId::new("main", id.name.to_ascii_lowercase()))
                } else {
                    peers.contains(*id)
                }
        }));
    }

    // Stable ordering without cloning or sorting the entire catalog.
    fn take<'a>(&mut self, candidates: impl Iterator<Item = &'a TableId>) {
        let limit = MAX_TABLES - self.ids.len();
        let mut sorted = BTreeSet::new();
        for id in candidates {
            sorted.insert(id);
            if sorted.len() > limit {
                sorted.pop_last();
                self.truncated = true;
            }
        }
        self.ids.extend(sorted.into_iter().cloned());
    }

    fn graph(self, mut metadata: Metadata) -> Graph {
        let mut graph = Graph {
            truncated: self.truncated || metadata.truncated,
            ..Graph::default()
        };
        if let Some(root) = self.root()
            && !metadata.tables.contains_key(root)
        {
            return graph;
        }
        if let Some(root) = self.root() {
            // Prefer incident edges to secondary links when the graph is dense.
            metadata
                .links
                .sort_by_key(|r| &r.from != root && &r.to != root);
        }
        let mut keys = Vec::new();
        let mut remaining = MAX_COLUMNS;
        for id in self.ids {
            let Some(mut def) = metadata.tables.remove(&id) else {
                continue;
            };
            if def.columns.len() > remaining {
                graph.truncated = true;
                break;
            }
            remaining -= def.columns.len();
            let primary = def
                .columns
                .iter()
                .filter(|col| col.primary)
                .map(|col| col.name.clone())
                .collect::<Vec<_>>();
            if !primary.is_empty() {
                def.unique.push(primary);
            }
            keys.push(def.unique);
            graph.nodes.push(Node {
                id,
                columns: def.columns,
            });
        }
        let index = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (&n.id, i))
            .collect::<HashMap<_, _>>();
        let columns = graph
            .nodes
            .iter()
            .map(|n| {
                n.columns
                    .iter()
                    .map(|c| (c.name.as_str(), c.nullable))
                    .collect::<HashMap<_, _>>()
            })
            .collect::<Vec<_>>();
        let mut pairs = 0;
        for link in metadata.links {
            let (Some(&from), Some(&to)) = (index.get(&link.from), index.get(&link.to)) else {
                continue;
            };
            if link.columns.is_empty()
                || link.columns.iter().any(|(a, b)| {
                    !columns[from].contains_key(a.as_str()) || !columns[to].contains_key(b.as_str())
                })
            {
                continue;
            }
            pairs += link.columns.len();
            if pairs > MAX_COLUMNS || graph.edges.len() == MAX_LINKS {
                graph.truncated = true;
                break;
            }
            let local = link
                .columns
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<HashSet<_>>();
            let optional = if self
                .match_full
                .get(&link.from)
                .is_some_and(|set| set.contains(&link.name))
            {
                local.iter().all(|name| columns[from][*name])
            } else {
                local.iter().any(|name| columns[from][*name])
            };
            // A unique subset also makes the whole foreign key unique.
            let unique = keys[from]
                .iter()
                .any(|key| !key.is_empty() && key.iter().all(|name| local.contains(name.as_str())));
            graph.edges.push(Edge {
                name: link.name,
                from,
                to,
                columns: link.columns,
                unique,
                optional,
            });
        }
        if self.focused && !graph.nodes.is_empty() {
            graph.retain_neighbors();
        }
        graph.edges.sort_by(|a, b| {
            (a.from, a.to, &a.name, &a.columns).cmp(&(b.from, b.to, &b.name, &b.columns))
        });
        graph
    }
}

impl Graph {
    // Metadata may change between discovery and reload. An unresolvable
    // reference, e.g. a dangling SQLite target, cannot establish adjacency.
    fn retain_neighbors(&mut self) {
        let mut keep = vec![false; self.nodes.len()];
        keep[0] = true;
        for link in &self.edges {
            if link.from == 0 || link.to == 0 {
                keep[link.from] = true;
                keep[link.to] = true;
            }
        }
        let mut remap = vec![0; keep.len()];
        let mut next = 0;
        self.nodes = std::mem::take(&mut self.nodes)
            .into_iter()
            .enumerate()
            .filter_map(|(i, node)| {
                if !keep[i] {
                    return None;
                }
                remap[i] = next;
                next += 1;
                Some(node)
            })
            .collect();
        self.edges.retain_mut(|edge| {
            if !keep[edge.from] || !keep[edge.to] {
                return false;
            }
            edge.from = remap[edge.from];
            edge.to = remap[edge.to];
            true
        });
    }
}

// Each query returns consecutive groups and one look-ahead row. Never turn
// part of a composite key into a different key or show a half-loaded table.
const ROW_LIMIT: i64 = MAX_COLUMNS as i64 + 1;
fn groups<K: Eq, V, E: Into<anyhow::Error>>(
    rows: impl IntoIterator<Item = Result<(K, V), E>>,
    truncated: &mut bool,
) -> Result<Vec<(K, Vec<V>)>> {
    let mut groups: Vec<(K, Vec<V>)> = Vec::new();
    for (i, row) in rows.into_iter().enumerate() {
        let (key, value) = row.map_err(Into::into)?;
        let current = groups.last_mut().filter(|(k, _)| *k == key);
        if i == MAX_COLUMNS {
            if current.is_some() {
                groups.pop();
            }
            *truncated = true;
            break;
        }
        if let Some((_, values)) = current {
            values.push(value);
        } else {
            groups.push((key, vec![value]));
        }
    }
    Ok(groups)
}
