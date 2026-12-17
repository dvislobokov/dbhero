use super::*;
use crate::db::{Source, lab};

fn row<const N: usize>(parts: [&str; N]) -> Row {
    parts.into_iter().map(str::to_owned).collect()
}

fn decode(ids: &[TableId], sets: [Vec<Row>; 3]) -> Metadata {
    let mut results = sets.into_iter();
    load(Engine::Ms, ids, |_, _| Ok(results.next().unwrap())).unwrap()
}

#[test]
fn empty_scope_never_queries_a_catalog() {
    let result = load(Engine::Ms, &[], |_, _| unreachable!()).unwrap();
    assert!(result.tables.is_empty() && result.links.is_empty());
}

#[test]
fn cap_and_bind_identifiers_once_per_batch() {
    let name = "name'; customer [x] ? @P2";
    let first = TableId::new("one", name);
    let mut ids = vec![first.clone(), first.clone()];
    ids.extend((1..=MAX_TABLES).map(|i| TableId::new("two", format!("t{i}"))));
    for engine in [Engine::Ms, Engine::Mysql, Engine::Maria] {
        let ms = engine == Engine::Ms;
        let mut calls = 0;
        let data = load(engine, &ids, |sql, args| {
            calls += 1;
            let copies = if !ms && calls == 3 { 2 } else { 1 };
            assert_eq!(args.len(), MAX_TABLES * 2 * copies);
            assert_eq!(args.iter().filter(|s| **s == name).count(), copies);
            assert!(!args.contains(&format!("t{MAX_TABLES}").as_str()));
            assert!(!sql.contains(name));
            let placeholder = if ms { "@P" } else { "?" };
            assert_eq!(sql.matches(placeholder).count(), args.len());
            assert!(sql.contains(if ms {
                "sys.tables"
            } else {
                "information_schema."
            }));
            let cap = if calls == 1 { MAX_COLUMNS } else { MAX_PARTS } + 1;
            let limit = if ms {
                format!("TOP ({cap})")
            } else {
                format!("LIMIT {cap}")
            };
            assert!(sql.contains(&limit));
            Ok(if calls == 1 {
                vec![row(["one", name, "id", "int", "0", "0"])]
            } else {
                vec![]
            })
        })
        .unwrap();
        assert_eq!(calls, 3);
        assert!(data.tables.contains_key(&first) && data.truncated);
    }
}

#[test]
fn composite_keys_and_references_preserve_column_order_and_direction() {
    let a = TableId::new("shop", "orders");
    let b = TableId::new("archive", "orders");
    let data = decode(
        &[a.clone(), b.clone(), a.clone()],
        [
            vec![
                row(["archive", "orders", "id", "bigint", "0", "0"]),
                row(["archive", "orders", "region", "char(2)", "0", "0"]),
                row(["shop", "orders", "region", "char(2)", "0", "0"]),
                row(["shop", "orders", "id", "bigint", "1", "0"]),
                row(["shop", "orders", "id", "bigint", "1", "0"]),
            ],
            vec![
                row(["archive", "orders", "pk", "1", "1", "region"]),
                row(["archive", "orders", "pk", "1", "2", "id"]),
                row(["shop", "orders", "uk", "0", "1", "region"]),
                row(["shop", "orders", "uk", "0", "2", "id"]),
                row(["shop", "orders", "uk_copy", "0", "1", "region"]),
                row(["shop", "orders", "uk_copy", "0", "2", "id"]),
            ],
            vec![
                row(["archive", "orders", "fk", "shop", "orders", "1", "id", "id"]),
                row([
                    "shop", "orders", "fk", "archive", "orders", "1", "region", "region",
                ]),
                row(["shop", "orders", "fk", "archive", "orders", "2", "id", "id"]),
                row([
                    "shop", "orders", "parent", "shop", "orders", "1", "id", "id",
                ]),
                row([
                    "shop", "orders", "parent", "shop", "orders", "1", "id", "id",
                ]),
            ],
        ],
    );
    assert!(!data.truncated);
    assert_eq!(data.tables.len(), 2);
    assert!(data.tables[&b].columns.iter().all(|c| c.primary));
    assert!(data.tables[&b].unique.is_empty());
    assert_eq!(data.tables[&a].columns.len(), 2);
    assert!(data.tables[&a].columns[1].nullable);
    assert_eq!(data.tables[&a].unique, [vec!["region", "id"]]);
    assert_eq!(data.links.len(), 3);
    assert_eq!((&data.links[0].from, &data.links[0].to), (&b, &a));
    assert_eq!((&data.links[1].from, &data.links[1].to), (&a, &b));
    assert_eq!(
        data.links[1].columns,
        [
            ("region".into(), "region".into()),
            ("id".into(), "id".into())
        ]
    );
    assert_eq!((&data.links[2].from, &data.links[2].to), (&a, &a));
}

#[test]
fn reject_partial_keys_and_inaccessible_endpoints_but_keep_neighbours() {
    let t = TableId::new("s", "t");
    let hidden = TableId::new("s", "hidden");
    let data = decode(
        &[t.clone(), hidden],
        [
            vec![
                row(["s", "t", "id", "int", "0", "0"]),
                row(["s", "T", "wrong", "int", "1", "0"]),
            ],
            vec![
                row(["s", "t", "expr", "0", "1", "id"]),
                row(["s", "t", "expr", "0", "2", ""]),
                row(["s", "t", "gap", "0", "2", "id"]),
                row(["s", "t", "pk", "1", "1", "id"]),
                row(["s", "t", "pk", "1", "2", "hidden"]),
            ],
            vec![
                row(["s", "t", "denied", "s", "hidden", "1", "id", "id"]),
                row(["s", "t", "partial", "s", "p", "1", "id", "id"]),
                row(["s", "t", "partial", "s", "p", "2", "id", ""]),
                row(["s", "t", "out", "s", "p", "1", "id", "id"]),
                row(["s", "c", "in", "s", "t", "1", "t_id", "id"]),
                row(["s", "a", "other", "s", "b", "1", "id", "id"]),
            ],
        ],
    );
    assert_eq!(data.tables.len(), 1);
    assert!(!data.tables[&t].columns[0].primary);
    assert!(data.tables[&t].unique.is_empty());
    assert_eq!(
        data.links.iter().map(|l| &*l.name).collect::<Vec<_>>(),
        ["out", "in"]
    );
}

#[test]
fn extra_row_discards_only_the_incomplete_group() {
    for sentinel in ["b", "c"] {
        let mut result = Metadata::default();
        let rows = vec![
            row(["s", "a", "1"]),
            row(["s", "b", "1"]),
            row(["s", sentinel, "2"]),
        ];
        let retained = bounded(rows, 3, 2, 2, &mut result).unwrap();
        assert_eq!(retained.len(), if sentinel == "b" { 1 } else { 2 });
        assert!(result.truncated);
    }
}

#[test]
fn cap_complete_links_independently_of_the_number_of_column_pairs() {
    let links = (0..=MAX_LINKS)
        .map(|n| row(["s", "t", &format!("fk{n:04}"), "s", "t", "1", "id", "id"]))
        .collect();
    let data = decode(
        &[TableId::new("s", "t")],
        [
            vec![row(["s", "t", "id", "bigint", "0", "0"])],
            vec![],
            links,
        ],
    );
    assert_eq!(data.links.len(), MAX_LINKS);
    assert!(data.truncated);
}

fn network(engine: Engine) -> Result<()> {
    use crate::db::diagram::{self, Scope};
    let source = lab::network(engine)?;
    let Source::Server(profile) = &source else {
        unreachable!()
    };
    let ms = engine == Engine::Ms;
    let schema = if ms { "dbo" } else { &profile.options.database };
    let id = |name: &str| TableId::new(schema, name);
    let customers = id("customers");
    let orders = id("orders");
    let parents = id("parents");
    let children = id("children");
    let archive = TableId::new("archive", "orders");
    let mut ids = vec![
        customers.clone(),
        orders.clone(),
        parents.clone(),
        children.clone(),
        orders.clone(),
        id("qa_edits"),
        id("customer_names"),
        id("nonexistent ' [table];"),
    ];
    if ms {
        ids.push(archive.clone());
    }
    let data = profile.diagram_metadata(&ids)?;
    assert!(!data.truncated);
    assert_eq!(data.tables.len(), if ms { 6 } else { 5 });
    assert!(!data.tables.contains_key(&id("customer_names"))); // view
    let fields = &data.tables[&customers].columns;
    assert_eq!(
        fields.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["id", "label", "city", "payload", "raw"]
    );
    assert!(fields[0].primary && !fields[0].nullable);
    assert!(!fields[1].primary && !fields[1].nullable);
    assert!(fields[2].nullable);
    assert_eq!(
        fields[1].ty.to_lowercase(),
        if ms { "nvarchar(120)" } else { "varchar(120)" }
    );
    assert_eq!(
        data.tables[&orders].columns[2].ty.to_lowercase(),
        "decimal(12,2)"
    );
    assert!(data.tables[&orders].columns[1].nullable);
    assert!(
        data.tables[&parents]
            .columns
            .iter()
            .all(|c| c.primary && !c.nullable)
    );
    assert!(
        data.tables[&children]
            .columns
            .iter()
            .all(|c| !c.primary && c.nullable)
    );
    assert!(data.tables[&customers].unique.is_empty()); // label has a non-unique index
    let pk = data.tables[&id("qa_edits")]
        .columns
        .iter()
        .filter(|c| c.primary)
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(pk, ["id", "tag"]);
    let refs = data
        .links
        .iter()
        .filter(|l| l.from == orders && l.to == customers)
        .collect::<Vec<_>>();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].columns, [("customer_id".into(), "id".into())]);
    assert!(data.links.iter().any(|l| l.from == children
        && l.to == parents
        && l.columns == [("x".into(), "x".into()), ("y".into(), "y".into())]));
    if ms {
        assert_eq!(fields[3].ty.to_lowercase(), "nvarchar(max)");
        assert_eq!(data.tables[&archive].columns[1].name, "note");
        assert!(!data.links.iter().any(|l| l.from == archive));
    }
    // A one-table request discovers neighbors in both directions. It does not
    // fetch their definitions until the next request.
    for single in [&customers, &orders] {
        let one = profile.diagram_metadata(std::slice::from_ref(single))?;
        assert_eq!(one.tables.len(), 1);
        assert!(one.tables.contains_key(single));
        assert!(
            one.links
                .iter()
                .any(|l| l.from == orders && l.to == customers)
        );
    }
    let graph = diagram::load(&source, &Scope::Table(parents.clone()), &ids)?;
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.edges.len(), 1);
    let edge = &graph.edges[0];
    assert_eq!(graph.nodes[edge.from].id, children);
    assert_eq!(graph.nodes[edge.to].id, parents);
    assert!(edge.optional && !edge.unique);
    let sql = diagram::join_sql(source.dialect(), &graph, edge, true);
    let rows = source.query(&sql)?.rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][2], "2");
    assert_eq!(rows[0][3], "x");
    Ok(())
}

#[test]
#[ignore = "Requires isolated MySQL fixture"]
fn mysql_diagram() -> Result<()> {
    network(Engine::Mysql)
}

#[test]
#[ignore = "Requires isolated MariaDB fixture"]
fn maria_diagram() -> Result<()> {
    network(Engine::Maria)
}

#[test]
#[ignore = "Requires isolated SQL Server fixture"]
fn mssql_diagram() -> Result<()> {
    network(Engine::Ms)
}
