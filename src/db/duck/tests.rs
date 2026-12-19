use super::*;
use crate::db::{
    browse::Browse,
    console::Session,
    diagram::{self, Scope, TableId},
    search,
};

// The writer connection is closed before the source opens the file.
fn fixture() -> (tempfile::TempDir, Source) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.duckdb");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (
            id INTEGER PRIMARY KEY, name VARCHAR NOT NULL, active BOOLEAN, price DOUBLE,
            amount DECIMAL(10,2), born DATE, seen TIMESTAMP, data BLOB, tags INTEGER[]);
         INSERT INTO items VALUES
            (1, 'Alpha', true, 1.5, 12.34, DATE '2024-02-29',
             TIMESTAMP '2024-02-29 13:14:15.5', '\\xDE\\xAD'::BLOB, [1, 2, 3]),
            (2, 'Beta', false, NULL, NULL, NULL, NULL, NULL, NULL),
            (3, 'Gamma', NULL, -0.25, -5.00, DATE '1969-12-31',
             TIMESTAMP '1969-12-31 23:59:59', ''::BLOB, []);
         CREATE TABLE orders (
            id INTEGER PRIMARY KEY, item_id INTEGER NOT NULL REFERENCES items (id),
            note VARCHAR UNIQUE);
         CREATE INDEX items_name ON items (name);
         CREATE VIEW item_ids AS SELECT id FROM items;
         CREATE SEQUENCE seq START 5 INCREMENT 2;
         CREATE SCHEMA extra;
         CREATE TABLE extra.notes (id INTEGER, body VARCHAR);",
    )
    .unwrap();
    drop(db);
    (dir, Source::DuckDb(path))
}

#[test]
fn profile_maps_to_the_source() {
    let src = Source::DuckDb("some/analytics.duckdb".into());
    assert_eq!(src.driver(), 10);
    assert_eq!(src.dialect(), Dialect::DuckDb);
    assert_eq!(src.label(), "analytics.duckdb");
    assert!(!src.remote());
}

#[test]
fn missing_file_is_never_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gone.duckdb");
    assert!(Source::DuckDb(path.clone()).catalog().is_err());
    assert!(!path.exists());
}

#[test]
fn new_file_is_a_valid_empty_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fresh.duckdb");
    create(&path).unwrap();
    assert!(path.exists());
    assert!(create(&path).is_err());
    let catalog = Source::DuckDb(path).catalog().unwrap();
    assert!(catalog.tables.is_empty());
    assert_eq!(catalog.schemas, ["main"]);
}

#[test]
fn catalog_follows_tree_order() {
    let (_dir, src) = fixture();
    let catalog = src.catalog().unwrap();
    let relations: Vec<_> = catalog
        .tables
        .iter()
        .map(|t| (t.schema.as_str(), t.name.as_str(), t.view))
        .collect();
    assert_eq!(
        relations,
        [
            ("main", "items", false),
            ("main", "orders", false),
            ("main", "item_ids", true),
            ("extra", "notes", false),
        ]
    );
    assert_eq!(catalog.schemas, ["main", "extra"]);
    assert_eq!(catalog.namespace.current.as_deref(), Some("main"));
}

#[test]
fn values_keep_their_types() {
    let (_dir, src) = fixture();
    let g = src.query("SELECT * FROM items ORDER BY id").unwrap();
    assert_eq!(
        g.columns,
        [
            "id", "name", "active", "price", "amount", "born", "seen", "data", "tags"
        ]
    );
    let r = &g.rows[0];
    assert_eq!(r[0], "1");
    assert_eq!(r[0].kind, Kind::Number);
    assert_eq!(r[1], "Alpha");
    assert_eq!(r[1].kind, Kind::Text);
    assert_eq!(r[2], "true");
    assert_eq!(r[2].boolean(), Some(true));
    assert_eq!(r[3], "1.5");
    assert_eq!(r[4], "12.34");
    assert_eq!(r[4].kind, Kind::Number);
    assert_eq!(r[5], "2024-02-29");
    assert_eq!(r[6], "2024-02-29 13:14:15.5");
    assert_eq!(r[7], "0xdead");
    assert_eq!(r[7].kind, Kind::Binary);
    assert_eq!(r[8], "[1, 2, 3]");
    let nulls = &g.rows[1];
    assert_eq!(nulls[2].boolean(), Some(false));
    assert!(nulls[3..].iter().all(|c| c.kind == Kind::Null));
    let r = &g.rows[2];
    assert_eq!(r[2].kind, Kind::Null);
    assert_eq!(r[3], "-0.25");
    assert_eq!(r[4], "-5.00");
    assert_eq!(r[5], "1969-12-31");
    assert_eq!(r[6], "1969-12-31 23:59:59");
    assert_eq!(r[7], "0x");
    assert_eq!(r[8], "[]");
}

#[test]
fn other_types_have_readable_text() {
    let (_dir, src) = fixture();
    let g = src
        .query(
            "SELECT 2::HUGEINT, 5::UTINYINT, 1.25::FLOAT, TIME '01:02:03.25',
                    INTERVAL '1 year 2 days 3 hours', {'a': 1, 'b': 'x'}, ['p', 'q'],
                    TIMESTAMP '2024-01-01 00:00:00'",
        )
        .unwrap();
    let row: Vec<_> = g.rows[0].iter().map(|c| c.text.as_str()).collect();
    assert_eq!(
        row,
        [
            "2",
            "5",
            "1.25",
            "01:02:03.25",
            "1 year 2 days 03:00:00",
            "{'a': 1, 'b': 'x'}",
            "['p', 'q']",
            "2024-01-01 00:00:00",
        ]
    );
}

#[test]
fn temporal_text_handles_edges() {
    assert_eq!(date(0), "1970-01-01");
    assert_eq!(date(-1), "1969-12-31");
    assert_eq!(date(19782), "2024-02-29");
    assert_eq!(
        timestamp(TimeUnit::Microsecond, 1_709_212_455_500_000),
        "2024-02-29 13:14:15.5"
    );
    assert_eq!(timestamp(TimeUnit::Second, -1), "1969-12-31 23:59:59");
    assert_eq!(timestamp(TimeUnit::Microsecond, i64::MAX), "infinity");
    assert_eq!(interval(0, 0, 0), "00:00:00");
    assert_eq!(
        interval(14, -1, -1_500_000_000),
        "1 year 2 months -1 day -00:00:01.5"
    );
}

#[test]
fn browsing_pages_with_a_stable_order() {
    let (_dir, src) = fixture();
    let t = src.describe("main", "items").unwrap();
    let req = Browse::default().request(&src, &t, 2).unwrap();
    let first = src.page(req.clone(), &Cancel::default()).unwrap();
    assert_eq!(first.rows.len(), 2);
    assert!(first.truncated);
    assert_eq!(first.rows[0][0], "1");
    let mut next = req;
    next.offset = 2;
    let second = src.page(next, &Cancel::default()).unwrap();
    assert_eq!(second.rows.len(), 1);
    assert!(!second.truncated);
    assert_eq!(second.rows[0][0], "3");
}

#[test]
fn browsing_cannot_write_or_chain_statements() {
    let (_dir, src) = fixture();
    for bad in [
        "DELETE FROM items",
        "SELECT 1; SELECT 2",
        "CREATE TABLE leaked (id INTEGER)",
        "SELECT missing FROM items",
    ] {
        assert!(src.query(bad).is_err(), "{bad}");
    }
    assert_eq!(
        src.query("SELECT count(*) FROM items").unwrap().rows[0][0],
        "3"
    );
}

#[test]
fn describe_reports_columns_keys_and_links() {
    let (_dir, src) = fixture();
    let t = src.describe("main", "items").unwrap();
    assert_eq!(t.primary, ["id"]);
    assert_eq!(t.fields.len(), 9);
    assert!(!t.fields[0].nullable && !t.fields[1].nullable && t.fields[2].nullable);
    let group = |t: &Table, title: &str| {
        t.groups
            .iter()
            .find(|g| g.title == title)
            .map(|g| g.items.clone())
            .unwrap_or_default()
    };
    let columns = group(&t, COL);
    assert_eq!(columns.len(), 9);
    assert_eq!(columns[0], ("id".to_owned(), "INTEGER · PK".to_owned()));
    assert_eq!(columns[1].1, "VARCHAR NOT NULL");
    assert_eq!(group(&t, KEY)[0].0, "PRIMARY KEY");
    assert!(group(&t, IDX).iter().any(|(name, _)| name == "items_name"));
    assert!(t.ddl.contains("CREATE TABLE") && t.ddl.ends_with(';'));
    assert!(t.ddl.contains("items_name"));
    assert!(t.links.iter().any(|l| l.incoming && l.table == "orders"));
    assert!(edit::read_only_reason(&t).is_some());

    let orders = src.describe("main", "orders").unwrap();
    assert_eq!(orders.links.len(), 1);
    let link = &orders.links[0];
    assert!(!link.incoming && link.table == "items");
    assert_eq!(link.columns, [("item_id".to_owned(), "id".to_owned())]);
    assert!(
        group(&orders, KEY)
            .iter()
            .any(|(name, cols)| name == "UNIQUE" && cols == "note")
    );

    let view = src.describe("main", "item_ids").unwrap();
    assert!(view.view && view.ddl.contains("VIEW"));
    assert!(src.describe("extra", "notes").is_ok());
    assert!(src.describe("main", "nope").is_err());
}

#[test]
fn console_runs_scripts_and_reports_changes() {
    let (_dir, src) = fixture();
    let session = Session::default();
    let run = |sql: &str| session.execute(&src, &Read::from(sql), &Cancel::default());

    let g = run("SELECT id, name FROM items ORDER BY id").unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].columns, ["id", "name"]);
    assert_eq!(g[0].rows.len(), 3);

    let g = run("INSERT INTO items (id, name) VALUES (10, 'Delta')").unwrap();
    assert_eq!(g[0].rows[0][0], "1");
    assert_eq!(g[0].rows[0][0].kind, Kind::Number);

    let g = run(
        "CREATE TABLE t2 (a INTEGER); INSERT INTO t2 VALUES (1), (2); SELECT sum(a) AS s FROM t2",
    )
    .unwrap();
    assert_eq!(g.last().unwrap().rows[0][0], "3");

    assert!(run("SELEC 1").is_err());
    assert!(run("-- nothing to run").is_ok());

    run("BEGIN").unwrap();
    assert!(session.status().unwrap().transaction);
    run("ROLLBACK").unwrap();
    assert!(!session.status().unwrap().transaction);

    // Another connection sees what the console committed.
    assert_eq!(
        src.query("SELECT count(*) FROM items").unwrap().rows[0][0],
        "4"
    );
}

#[test]
fn search_finds_relations_and_columns() {
    let (_dir, src) = fixture();
    let page = src.search_catalog("ite", 0, &Cancel::default()).unwrap();
    let has =
        |name: &str, kind: search::Kind| page.hits.iter().any(|h| h.name == name && h.kind == kind);
    assert!(has("items", search::Kind::Table));
    assert!(has("item_ids", search::Kind::View));
    assert!(has("item_id", search::Kind::Column("orders".into())));
    let page = src.search_catalog("SUM", 0, &Cancel::default()).unwrap();
    assert!(page.hits.iter().any(|h| h.name == "sum"));
}

#[test]
fn editor_metadata_is_available() {
    let (_dir, src) = fixture();
    let symbols = src.symbols().unwrap();
    assert!(
        symbols
            .items
            .iter()
            .any(|s| s.name == "sum" && s.kind == SymbolKind::Aggregate)
    );
    assert!(
        symbols
            .items
            .iter()
            .any(|s| s.name == "read_csv" && s.kind == SymbolKind::Module)
    );
    let columns = src
        .editor_columns(&[("main".into(), "orders".into())])
        .unwrap();
    assert_eq!(columns[0][1], ("item_id".to_owned(), "INTEGER".to_owned()));
}

#[test]
fn object_folders_are_paged() {
    let (_dir, src) = fixture();
    let sequences = src.objects("main", Category::Sequences, 0).unwrap();
    assert_eq!(
        sequences.items,
        [("seq".to_owned(), "BIGINT · step 2".to_owned())]
    );
    let functions = src.objects("main", Category::Functions, 0).unwrap();
    assert_eq!(functions.items.len(), PAGE_SIZE);
    assert!(functions.more);
    assert!(
        !src.objects("main", Category::Aggregates, 0)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(src.objects("main", Category::Roles, 0).is_err());
}

#[test]
fn diagram_draws_foreign_keys() {
    let (_dir, src) = fixture();
    let ids: Vec<_> = src
        .catalog()
        .unwrap()
        .tables
        .iter()
        .map(|t| TableId::new(&t.schema, &t.name))
        .collect();
    let graph = diagram::load(&src, &Scope::Database, &ids).unwrap();
    // Views have no keys to draw.
    assert_eq!(graph.nodes.len(), 3);
    assert_eq!(graph.edges.len(), 1);
    let edge = &graph.edges[0];
    assert_eq!(graph.nodes[edge.from].id.name, "orders");
    assert_eq!(graph.nodes[edge.to].id.name, "items");
    assert_eq!(edge.columns, [("item_id".to_owned(), "id".to_owned())]);
    assert!(!edge.optional);

    let focused = Scope::Table(TableId::new("main", "items"));
    let graph = diagram::load(&src, &focused, &ids).unwrap();
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.edges.len(), 1);
}
