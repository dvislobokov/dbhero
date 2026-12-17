use super::*;

fn main_id(name: &str) -> TableId {
    TableId::new("main", name)
}

fn demo_with(sql: &str) -> Result<Source> {
    let source = Source::demo();
    source.sqlite_for_write()?.execute_batch(sql)?;
    Ok(source)
}

fn names(graph: &Graph) -> Vec<&str> {
    graph.nodes.iter().map(|n| n.id.name.as_str()).collect()
}

#[test]
fn sqlite_scopes_filter_unavailable_tables_and_views() -> Result<()> {
    let source = Source::demo();
    let mut ids = [
        "orders",
        "customers",
        "audit",
        "cities",
        "orders",
        "missing",
        "top_customers",
    ]
    .map(main_id);
    let all = load(&source, &Scope::Database, &ids)?;
    assert_eq!(names(&all), ["audit", "cities", "customers", "orders"]);
    assert_eq!(all.edges.len(), 2);
    assert!(!all.truncated);
    ids.reverse();
    assert_eq!(load(&source, &Scope::Schema("main".into()), &ids)?, all);
    assert!(
        load(&source, &Scope::Schema("temp".into()), &ids)?
            .nodes
            .is_empty()
    );

    let customers = Scope::Table(main_id("CUSTOMERS"));
    let graph = load(&source, &customers, &ids)?;
    assert_eq!(names(&graph), ["customers", "cities", "orders"]);
    assert_eq!(
        graph
            .edges
            .iter()
            .map(|e| (e.from, e.to))
            .collect::<Vec<_>>(),
        [(0, 1), (2, 0)]
    );
    assert!(graph.edges.iter().all(|e| !e.unique && e.optional));
    assert_eq!(
        names(&load(&source, &customers, &[main_id("customers")])?),
        ["customers"]
    );
    assert!(
        load(&source, &customers, &[main_id("orders")])?
            .nodes
            .is_empty()
    );
    assert_eq!(
        names(&load(&source, &Scope::Table(main_id("cities")), &ids)?),
        ["cities", "customers"]
    );
    Ok(())
}

#[test]
fn sqlite_ordered_implicit_pk_and_quoted_case_insensitive_names() -> Result<()> {
    let source = demo_with(
        r#"
        CREATE TABLE "Par""ent;--" (Code TEXT, Tenant INT, PRIMARY KEY(Tenant, Code)) WITHOUT ROWID;
        CREATE TABLE child (Org INT NOT NULL, Tag TEXT, LOWER_tag TEXT AS (lower(Tag)),
             FOREIGN KEY (ORG, tag) REFERENCES "PAR""ENT;--");
        CREATE UNIQUE INDEX uq_child ON child(tag, org);
        CREATE TABLE one (x INT NOT NULL, y TEXT NOT NULL, UNIQUE (x),
             FOREIGN KEY(x,y) REFERENCES "par""ent;--"(TENANT,code));
        CREATE TABLE bad (x INT REFERENCES "par""ent;--");
    "#,
    )?;
    let parent = main_id("Par\"ent;--");
    let ids = [
        parent.clone(),
        main_id("child"),
        main_id("one"),
        main_id("bad"),
    ];
    let g = load(&source, &Scope::Table(parent), &ids)?;
    assert_eq!(names(&g), ["Par\"ent;--", "child", "one"]);
    assert!(g.nodes[0].columns.iter().all(|c| c.primary && !c.nullable));
    assert_eq!(g.nodes[1].columns[2].name, "LOWER_tag");
    assert_eq!(g.edges.len(), 2);
    let child = &g.edges[0];
    assert_eq!(
        child.columns,
        [
            ("Org".into(), "Tenant".into()),
            ("Tag".into(), "Code".into())
        ]
    );
    assert!(child.unique && child.optional);
    let one = &g.edges[1];
    assert_eq!(
        one.columns,
        [("x".into(), "Tenant".into()), ("y".into(), "Code".into())]
    );
    assert!(one.unique && !one.optional);
    Ok(())
}

#[test]
fn sqlite_self_references_cycles_and_repeated_foreign_keys() -> Result<()> {
    let source = demo_with(
        "
        CREATE TABLE a (id INTEGER PRIMARY KEY,
             x INTEGER REFERENCES b, y INTEGER REFERENCES b, parent INTEGER REFERENCES a);
        CREATE UNIQUE INDEX conditional ON a(x) WHERE id>0;
        CREATE UNIQUE INDEX mixed ON a(y, lower(x));
        CREATE TABLE b (id INTEGER PRIMARY KEY REFERENCES a);
        CREATE TABLE c (id INTEGER PRIMARY KEY, b_id INTEGER REFERENCES b);
    ",
    )?;
    let ids = ["a", "b", "c"].map(main_id);
    let g = load(&source, &Scope::Table(main_id("a")), &ids)?;
    assert_eq!(names(&g), ["a", "b"]);
    assert_eq!(g.edges.len(), 4);
    assert_eq!((g.edges[0].from, g.edges[0].to), (0, 0));
    assert_eq!(g.edges[0].columns, [("parent".into(), "id".into())]);
    let repeated = &g.edges[1..3];
    assert!(
        repeated
            .iter()
            .all(|e| (e.from, e.to, e.unique, e.optional) == (0, 1, false, true))
    );
    assert_ne!(repeated[0].name, repeated[1].name);
    assert_ne!(repeated[0].columns, repeated[1].columns);
    let reverse = &g.edges[3];
    assert_eq!(
        (reverse.from, reverse.to, reverse.unique, reverse.optional),
        (1, 0, true, false)
    );
    assert_eq!(load(&source, &Scope::Table(main_id("a")), &ids)?, g);
    Ok(())
}

#[test]
fn sqlite_primary_keys_are_not_always_non_nullable() -> Result<()> {
    let source = demo_with(
        "
        CREATE TABLE plain (id TEXT PRIMARY KEY);
        CREATE TABLE reverse (id INTEGER PRIMARY KEY DESC);
        CREATE TABLE strict_key (id TEXT PRIMARY KEY) STRICT;
        CREATE TABLE aliased (id INTEGER PRIMARY KEY);
    ",
    )?;
    let ids = ["plain", "reverse", "strict_key", "aliased"].map(main_id);
    let g = load(&source, &Scope::Database, &ids)?;
    assert_eq!(names(&g), ["aliased", "plain", "reverse", "strict_key"]);
    assert_eq!(
        g.nodes
            .iter()
            .map(|n| n.columns[0].nullable)
            .collect::<Vec<_>>(),
        [false, true, true, false]
    );
    Ok(())
}

#[test]
fn diagram_limits_keep_the_focus_and_only_complete_groups() -> Result<()> {
    let source = Source::demo();
    let db = source.sqlite_for_write()?;
    db.execute_batch("CREATE TABLE zz(id INTEGER PRIMARY KEY)")?;
    let mut ids = vec![main_id("zz")];
    for i in 0..MAX_TABLES {
        let name = format!("t{i:03}");
        db.execute_batch(&format!("CREATE TABLE {name}(owner INT REFERENCES zz)"))?;
        ids.push(main_id(&name));
    }
    let g = load(&source, &Scope::Database, &ids)?;
    assert_eq!(g.nodes.len(), MAX_TABLES);
    assert!(g.truncated && g.edges.is_empty());
    let g = load(&source, &Scope::Table(main_id("zz")), &ids)?;
    assert_eq!(g.nodes[0].id, main_id("zz"));
    assert_eq!(g.nodes.len(), MAX_TABLES);
    assert_eq!(g.edges.len(), MAX_TABLES - 1);
    assert!(g.truncated);

    let mut truncated = false;
    let items = (0..=MAX_COLUMNS).map(|i| Ok::<_, anyhow::Error>((i / (MAX_COLUMNS - 1), i)));
    let kept = groups(items, &mut truncated)?;
    assert!(truncated);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].1.len(), MAX_COLUMNS - 1);
    Ok(())
}

#[test]
fn graph_preserves_schemas_and_rejects_missing_endpoints() {
    let public = TableId::new("public", "orders");
    let archive = TableId::new("archive", "orders");
    let ids = [public.clone(), archive.clone()];
    let schema = Selection::new(&Scope::Schema("archive".into()), &ids, false);
    assert_eq!(schema.ids, std::slice::from_ref(&archive));
    let mut selected = Selection::new(&Scope::Table(public.clone()), &ids, false);
    selected.expand(
        &ids,
        BTreeSet::from([archive.clone(), TableId::new("hidden", "orders")]),
        false,
    );
    selected
        .match_full
        .insert(public.clone(), BTreeSet::from(["full".into()]));
    let mut m = Metadata::default();
    for id in &ids {
        m.tables.insert(
            id.clone(),
            Definition {
                columns: vec![
                    Column {
                        name: "a".into(),
                        primary: true,
                        ..Default::default()
                    },
                    Column {
                        name: "b".into(),
                        nullable: true,
                        primary: true,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        );
    }
    for name in ["full", "simple", "invalid"] {
        m.links.push(Reference {
            name: name.into(),
            from: public.clone(),
            to: archive.clone(),
            columns: vec![
                ("a".into(), "a".into()),
                (
                    "b".into(),
                    if name == "invalid" {
                        "absent".into()
                    } else {
                        "b".into()
                    },
                ),
            ],
        });
    }
    let g = selected.graph(m);
    assert_eq!(g.nodes[0].id, public);
    assert_eq!(g.nodes[1].id, archive);
    assert_eq!(g.edges.len(), 2);
    assert!(g.edges.iter().all(|e| e.from == 0 && e.to == 1 && e.unique));
    assert!(!g.edges[0].optional && g.edges[1].optional);
}

#[test]
fn sqlite_column_limit_drops_only_the_unfinished_table() -> Result<()> {
    let source = Source::demo();
    let db = source.sqlite_for_write()?;
    let fields = (0..1000)
        .map(|i| format!("c{i} INT"))
        .collect::<Vec<_>>()
        .join(",");
    let mut ids = Vec::new();
    for i in 0..=MAX_COLUMNS / 1000 {
        let name = format!("wide{i}");
        db.execute_batch(&format!("CREATE TABLE {name}({fields})"))?;
        ids.push(main_id(&name));
    }
    let g = load(&source, &Scope::Database, &ids)?;
    assert!(g.truncated);
    assert_eq!(g.nodes.len(), MAX_COLUMNS / 1000);
    assert!(g.nodes.iter().all(|n| n.columns.len() == 1000));
    Ok(())
}

#[test]
fn graph_caps_complete_links_and_marks_truncation() {
    let id = main_id("self");
    let selected = Selection::new(&Scope::Database, std::slice::from_ref(&id), true);
    let mut m = Metadata::default();
    m.tables.insert(
        id.clone(),
        Definition {
            columns: vec![Column {
                name: "id".into(),
                primary: true,
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    m.links.extend((0..=MAX_LINKS).map(|i| Reference {
        name: format!("fk_{i}"),
        from: id.clone(),
        to: id.clone(),
        columns: vec![("id".into(), "id".into())],
    }));
    let g = selected.graph(m);
    assert_eq!(g.edges.len(), MAX_LINKS);
    assert!(g.truncated);
}

#[test]
#[ignore = "read-only dev/fixtures/postgres.sql"]
fn postgres_diagram() -> Result<()> {
    let source = crate::db::lab::postgres()?;
    let public = |name| TableId::new("public", name);
    let mut ids = [
        "customers",
        "orders",
        "children",
        "parents",
        "customer_names",
    ]
    .map(public)
    .to_vec();
    ids.extend([
        TableId::new("archive", "orders"),
        TableId::new("Double \" Quote", "orders"),
        TableId::new("public", "orders'; SELECT 1;--"),
    ]);
    let g = load(&source, &Scope::Database, &ids)?;
    assert_eq!(g.nodes.len(), 6);
    assert!(!g.truncated);
    assert_eq!(g.edges.len(), 2);
    assert!(g.edges.iter().all(|e| e.optional && !e.unique));
    let child = g
        .edges
        .iter()
        .find(|e| g.nodes[e.from].id == public("children"))
        .unwrap();
    assert_eq!(
        child.columns,
        [("x".into(), "x".into()), ("y".into(), "y".into())]
    );
    assert_eq!(g.nodes[child.to].id, public("parents"));
    let sql = super::join_sql(source.dialect(), &g, child, true);
    let rows = source.query(&sql)?.rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][2], "2");
    assert_eq!(rows[0][3], "x");
    assert!(
        g.nodes[child.to]
            .columns
            .iter()
            .all(|c| c.primary && !c.nullable)
    );
    let g = load(&source, &Scope::Table(public("customers")), &ids)?;
    assert_eq!(names(&g), ["customers", "orders"]);
    assert_eq!(g.edges[0].columns, [("customer_id".into(), "id".into())]);
    assert_eq!(g.nodes[1].columns[2].ty, "numeric(12,2)");
    assert_eq!(g.nodes[1].id, public("orders"));
    Ok(())
}
