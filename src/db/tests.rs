use super::*;
#[test]
fn sample() {
    let grid = Source::demo().query(SAMPLE).unwrap();
    assert_eq!(grid.rows.len(), 12);
    assert_eq!(grid.rows[0][1], "Марк Белов");
}
#[test]
fn read_only() {
    for bad in [
        "",
        "SELECT missing",
        "SELECT 1; SELECT 2",
        "UPDATE customers SET orders=0 RETURNING id",
        "ATTACH ':memory:' AS other",
        "PRAGMA query_only=0",
        "SELECT zeroblob(2000000)",
    ] {
        assert!(Source::demo().query(bad).is_err(), "{bad}")
    }
}
#[test]
fn empty() {
    let g = Source::demo()
        .query("SELECT city FROM customers WHERE 0")
        .unwrap();
    assert!(g.rows.is_empty());
    assert_eq!(g.columns, ["city"])
}
#[test]
fn limits() {
    let g = Source::demo()
        .query("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n) SELECT i FROM n")
        .unwrap();
    assert!(g.truncated);
    assert_eq!(g.rows.len(), LIMIT)
}
#[test]
fn introspection() {
    let tables = Source::demo().catalog().unwrap().tables;
    assert!(tables.iter().all(|t| !t.loaded && t.groups.is_empty()));
    let t = Source::demo().describe("main", "customers").unwrap();
    for group in [COL, KEY, IDX, FK, REFS, TRIGGER] {
        assert!(t.groups.iter().any(|g| g.title == group), "{group}")
    }
    for t in tables {
        Source::demo().query(&t.sql()).unwrap();
    }
}
#[test]
fn file() {
    let path = std::env::temp_dir().join(format!(
        "db-hero-test-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE \"my table\"(a); INSERT INTO \"my table\" VALUES(42);")
        .unwrap();
    let file = Source::File(path.clone());
    let t = file.catalog().unwrap().tables;
    assert_eq!(file.query(&t[0].sql()).unwrap().rows[0][0], "42");
    std::fs::remove_file(path).unwrap()
}

#[test]
#[ignore = "Requires db-hero-lab"]
fn postgres_lab() {
    let profile = crate::profiles::list()
        .unwrap()
        .into_iter()
        .find(|item| item.name == "Стенд DB Hero")
        .expect("Сохраните профиль стенда");
    let source = profile.prepare(&profile.read_secrets().unwrap()).unwrap();
    let estimate = pg::explain(&source, "SELECT 1", false).unwrap();
    assert!(estimate[0]["Plan"]["Actual Rows"].is_null());
    let actual = pg::explain(&source, "SELECT generate_series(1, 240)", true).unwrap();
    assert_eq!(actual[0]["Plan"]["Actual Rows"], 240);
    assert!(pg::explain(&source, "SELECT 1; SELECT 2", true).is_err());
    let mut previous = None;
    for sql in [
        include_str!("../../dev/explain-index.sql"),
        include_str!("../../dev/explain-scan.sql"),
    ] {
        let (analyze, query) = crate::explain::prefix(sql).unwrap();
        assert!(analyze);
        let query = query.trim().trim_end_matches(';');
        let plan = pg::explain(&source, query, true).unwrap();
        // The optimizer can change its scan strategy as statistics evolve.
        assert!(plan[0]["Plan"]["Plans"].is_array());
        assert!(plan[0]["Execution Time"].is_number());
        let grid = source.query(query).unwrap();
        let rows: Vec<Vec<_>> = grid
            .rows
            .into_iter()
            .map(|row| row.iter().map(|c| c.text.clone()).collect())
            .collect();
        if let Some(previous) = previous {
            assert_eq!(rows, previous);
        }
        previous = Some(rows);
    }
    use crate::export::{Format, Progress, Rows, save};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("postgres.json");
    let rows = Rows::all(
        source.clone(),
        "SELECT i, i%2=0 AS even, NULL::text AS empty FROM generate_series(1,12001) AS i".into(),
    );
    assert_eq!(
        save(&path, Format::Json, rows, &Progress::default()).unwrap(),
        12001
    );
    let records: Vec<serde_json::Value> =
        serde_json::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    assert_eq!(
        records[12000],
        serde_json::json!({"i":12001,"even":false,"empty":null})
    );
    let tables = source.catalog().unwrap().tables;
    assert!(tables.iter().any(|t| t.name == "customers" && !t.loaded));
    for kind in catalog::PG {
        let objects = source
            .objects("pg_catalog", *kind, 0)
            .unwrap_or_else(|e| panic!("{kind:?}: {e:#}"));
        assert!(objects.items.len() <= catalog::PAGE_SIZE);
        if *kind == catalog::Category::Functions {
            assert!(objects.more);
            assert!(
                !source
                    .objects("pg_catalog", *kind, 1)
                    .unwrap()
                    .items
                    .is_empty()
            );
        }
    }
    let customers = source.describe("public", "customers").unwrap();
    for title in [IDX, REFS, KEY, COL] {
        assert!(customers.groups.iter().any(|g| g.title == title))
    }
    let result = source.query(SAMPLE).unwrap();
    assert_eq!(result.rows.len(), 3);
    assert_eq!(result.rows[0][1], "Марк Белов");
    assert!(source.query("SELECT 1; SELECT 2").is_err());
    assert!(source.query("DELETE FROM customers RETURNING *").is_err());
    assert!(
        source
            .query("SELECT generate_series(1,1000)")
            .unwrap()
            .truncated
    );
}

#[test]
fn validate_postgres_options() {
    use pg::{Identity, Mode, Options};
    assert_eq!(Options::default().mode.name(), "verify-full");
    assert!(
        Options {
            port: 0,
            ..Default::default()
        }
        .prepare()
        .is_err()
    );
    assert!(
        Options {
            connect_timeout: 0,
            ..Default::default()
        }
        .prepare()
        .is_err()
    );
    assert!(
        Options {
            mode: Mode::Disable,
            binding: postgres::config::ChannelBinding::Require,
            ..Default::default()
        }
        .prepare()
        .is_err()
    );
    assert!(
        Options {
            mode: Mode::Require,
            identity: Identity::Pem {
                cert: "cert".into(),
                key: PathBuf::new(),
                password: Default::default()
            },
            ..Default::default()
        }
        .prepare()
        .is_err()
    );
    assert!(
        Options {
            ca: Some("missing_ca.pem".into()),
            ..Default::default()
        }
        .prepare()
        .is_err()
    );
}

#[test]
#[ignore = "Requires a temporary local PostgreSQL with certificate authentication"]
fn postgres_mtls() {
    use pg::{Identity, Mode, Options};
    let dir = PathBuf::from(std::env::var_os("DB_HERO_TLS_TEST_DIR").unwrap());
    let pem = |name: &str| Identity::Pem {
        cert: dir.join("client.crt"),
        key: dir.join(name),
        password: zeroize::Zeroizing::new("test-only".into()),
    };
    let pfx = |password: &str| Identity::Pfx {
        file: dir.join("client.p12"),
        password: zeroize::Zeroizing::new(password.into()),
    };
    let settings = |identity| Options {
        user: "dbhero".into(),
        hostaddr: Some("127.0.0.1".parse().unwrap()),
        port: 25439,
        ca: Some(dir.join("ca.crt")),
        identity,
        app_name: "DB Hero TLS test".into(),
        statement_timeout: 7000,
        ..Default::default()
    };
    for identity in [pem("client.key"), pem("encrypted.key"), pfx("test-only")] {
        let source = settings(identity).prepare().unwrap();
        let report = pg::check(&source).unwrap();
        assert!(
            report.contains("TLS") && report.contains(crate::i18n::using_cert()),
            "{report}"
        );
        let session = source
            .query(
                "SELECT current_user, current_setting('application_name'),
                    current_setting('statement_timeout')",
            )
            .unwrap();
        assert_eq!(
            session.rows[0].as_slice(),
            ["dbhero", "DB Hero TLS test", "7s"]
        );
        source.catalog().unwrap();
    }
    for mode in Mode::ALL {
        let mut cfg = settings(pem("client.key"));
        cfg.mode = mode;
        cfg.host = "wrong-name.invalid".into();
        let result = pg::check(&cfg.prepare().unwrap());
        if matches!(mode, Mode::Disable | Mode::VerifyFull) {
            assert!(result.is_err())
        } else {
            assert!(result.unwrap().contains("TLS"))
        }
    }
    let mut cfg = settings(pem("client.key"));
    cfg.ca = Some(dir.join("client.crt"));
    assert!(pg::check(&cfg.prepare().unwrap()).is_err());
    assert!(pg::check(&settings(Identity::None).prepare().unwrap()).is_err());
    assert!(settings(pfx("bad-password")).prepare().is_err());
    assert!(settings(pem("server.key")).prepare().is_err());
}

#[test]
fn sqlite_object_pages() {
    for &kind in catalog::SQLITE {
        let rows = Source::demo().objects("main", kind, 0).unwrap();
        assert!(rows.items.len() <= catalog::PAGE_SIZE);
        if kind == catalog::Category::Functions {
            assert!(rows.more);
            let next = Source::demo().objects("main", kind, 1).unwrap();
            assert!(!next.items.is_empty());
            assert_ne!(rows.items, next.items);
        }
    }
    let order = Source::demo().describe("main", "orders").unwrap();
    assert!(order.groups.iter().any(|g| g.title == FK));
}

#[test]
fn generated_rows_and_built_queries_run_on_sqlite() {
    use crate::datagen::{Rule, inserts, plan};
    use crate::editor::Dialect;
    let source = Source::demo();
    let count = |table: &str| -> i64 {
        source
            .query(&format!("SELECT COUNT(*) FROM {table}"))
            .unwrap()
            .rows[0][0]
            .parse()
            .unwrap()
    };
    for name in ["customers", "orders"] {
        let t = source.describe("main", name).unwrap();
        let mut columns = plan(&t);
        // SQLite fills INTEGER PRIMARY KEY itself; force the automatic sequence to cover it.
        for c in columns.iter_mut().filter(|c| t.primary.contains(&c.name)) {
            c.rule = Rule::Sequence;
            c.parameter = "auto".into();
        }
        let table = source.table_name(&t.schema, &t.name);
        let before = count(&table);
        let db = source.sqlite_for_write().unwrap();
        for sql in inserts(Dialect::Sqlite, &table, &columns, 120, 50, 11) {
            db.execute_batch(&sql)
                .unwrap_or_else(|e| panic!("{e:#}\n{sql}"));
        }
        assert_eq!(count(&table) - before, 120, "{name}");
    }
    let orphans = "orders o WHERE o.customer_id IS NOT NULL AND NOT EXISTS \
        (SELECT 1 FROM customers c WHERE c.id = o.customer_id)";
    assert_eq!(count(orphans), 0);

    use crate::query::{Filter, Join, JoinKind, Op, Query, Sort, TableRef};
    let q = Query {
        table: Some(TableRef {
            schema: "main".into(),
            name: "orders".into(),
        }),
        columns: vec!["id".into(), "t1.name".into()],
        joins: vec![Join {
            kind: JoinKind::Left,
            table: TableRef {
                schema: "main".into(),
                name: "customers".into(),
            },
            left: "customer_id".into(),
            right: "id".into(),
        }],
        filters: vec![Filter {
            column: "total".into(),
            op: Op::Ge,
            value: "0".into(),
            ..Default::default()
        }],
        order: vec![Sort {
            column: "id".into(),
            desc: true,
        }],
        distinct: false,
        limit: Some(5),
    };
    let grid = source.query(&q.build(Dialect::Sqlite)).unwrap();
    assert_eq!(grid.rows.len(), 5);
}
