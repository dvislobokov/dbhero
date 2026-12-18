use super::*;

#[test]
fn separates_view_kinds() {
    assert_eq!(relation("ReplacingMergeTree"), "Tables");
    assert_eq!(relation("MaterializedView"), "Materialized views");
    assert_eq!(relation("View"), "Views");
}

use crate::db::browse::{Browse, Operator, Predicate};
use crate::db::console::Session;
use crate::export::{self, Format, Progress};

fn options(port: u16) -> Options {
    Options {
        host: "127.0.0.1".into(),
        port,
        database: "dbhero_test".into(),
        tls: Tls::Disable,
        ca: None,
        connect_timeout: 5,
        statement_timeout: 15000,
        windows_auth: false,
        shared_memory: false,
    }
}

#[test]
fn profiles_validate_endpoints_and_use_http_ports() -> Result<()> {
    let driver = Engine::ClickHouse;
    assert_eq!((driver.port(false), driver.port(true)), (8123, 8443));
    let mut o = options(8123);
    for host in [
        "http://localhost",
        "someone@example.org",
        "localhost:9000",
        "127.0.0.1?user=someone",
        "x\nheader",
    ] {
        o.host = host.into();
        assert!(driver.prepare(&o, "", "").is_err());
    }
    o.host = "[::1]".into();
    o.database.clear();
    let src = driver.prepare(&o, "", "")?;
    assert_eq!(src.endpoint(), "[::1]:8123");
    assert_eq!(src.label(), "default");
    assert_eq!(src.in_database("logs")?.label(), "logs");
    assert_eq!(src.driver(), 8);
    assert!(!crate::db::create::supports(src.dialect(), "default"));
    Ok(())
}

#[test]
fn browse_quotes_literals_and_does_not_claim_unique_merge_tree_keys() -> Result<()> {
    let s = Engine::ClickHouse.prepare(&options(8123), "", "")?;
    let t = Table {
        schema: "odd db".into(),
        name: "events".into(),
        primary: vec!["id".into()],
        ..Default::default()
    };
    let filter = Predicate::new("text".into(), Operator::Contains, "it's\\%_; DROP".into());
    let read = Browse {
        filters: vec![filter],
        ..Default::default()
    }
    .request(&s, &t, 50)?;
    assert!(!read.browse.as_ref().unwrap().stable);
    assert!(read.sql.contains(r"'it\'s\\%_; DROP'"));
    assert_eq!(context::segments(&read.sql, s.dialect()).len(), 1);
    Ok(())
}

fn execute(s: &Session, db: &Source, sql: &str) -> Result<Grid> {
    let read = Read {
        limit: 37,
        ..Read::from(sql)
    };
    s.execute(db, &read, &Cancel::default())?
        .pop()
        .context("missing grid")
}

fn live_source() -> Result<Source> {
    Engine::ClickHouse.prepare(
        &options(std::env::var("DBHERO_CH_PORT")?.parse()?),
        "dbhero",
        &std::env::var("DBHERO_CH_PASSWORD")?,
    )
}

#[test]
#[ignore = "dev/test-clickhouse.sh"]
fn live_http_catalog_console_paging_and_export() -> Result<()> {
    let src = live_source()?;
    let Source::Driver(p) = &src else {
        unreachable!()
    };
    assert!(p.check()?.contains("dbhero_test"));
    let session = Session::default();
    let run = |sql: &str| execute(&session, &src, sql);
    assert_eq!(run("SELECT currentDatabase()")?.rows[0][0], "dbhero_test");
    let flags = run("SELECT toBool(1) AS enabled, toBool(0) AS disabled")?;
    assert_eq!(flags.rows[0][0].boolean(), Some(true));
    assert_eq!(flags.rows[0][1].boolean(), Some(false));
    let output = tempfile::tempdir()?;
    let path = output.path().join("flags.json");
    export::save(
        &path,
        Format::Json,
        export::Rows::all(src.clone(), flags.request),
        &Progress::default(),
    )?;
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(
        written,
        serde_json::json!([{"enabled":true,"disabled":false}])
    );
    let cancel = Cancel::default();
    let table = format!("events_{}", uuid::Uuid::new_v4().simple());
    let view = format!("view_{table}");
    run(&format!("CREATE TABLE {table} (id UInt64, label String, payload Nullable(String), ts Date, INDEX idx_id id TYPE minmax GRANULARITY 1)
        ENGINE = MergeTree PARTITION BY toYYYYMM(ts) ORDER BY id"))?;
    run(&format!("CREATE VIEW {view} AS SELECT id FROM {table}"))?;
    let empty = run(&format!("SELECT * FROM {table}"))?;
    assert!(empty.rows.is_empty());
    assert_eq!(empty.columns, ["id", "label", "payload", "ts"]);
    run(&format!(
        "INSERT INTO {table} SELECT number, concat('a%;_', toString(number)), NULL, today() FROM numbers(1201)"
    ))?;
    let catalog = src.catalog()?;
    assert!(catalog.siblings.iter().any(|name| name == "system"));
    assert!(catalog.tables.iter().any(|t| t.name == view && t.view));
    assert!(catalog.tables.iter().any(|t| t.name == table && !t.view));
    let t = src.describe("dbhero_test", &table)?;
    assert!(t.ddl.contains("MergeTree"));
    assert_eq!(t.primary, ["id"]);
    assert!(
        t.groups
            .iter()
            .any(|g| g.title == IDX && g.items[0].0 == "idx_id")
    );
    assert_eq!(t.fields.len(), 4);
    assert!(!t.transactional);
    let columns = src.editor_columns(&[("dbhero_test".into(), table.clone())])?;
    assert_eq!(columns[0][0], ("id".into(), "UInt64".into()));
    let hits = src.search_catalog("paylo", 0, &cancel)?;
    assert!(hits.hits.iter().any(|h| h.table() == Some(table.as_str())));
    assert!(
        src.search_catalog("' OR 1 = 1 %", 0, &cancel)?
            .hits
            .is_empty()
    );
    for category in catalog::CLICKHOUSE {
        assert!(!src.objects("dbhero_test", *category, 0)?.items.is_empty());
    }
    let symbols = src.symbols()?;
    let routine = format!("add_one_{}", uuid::Uuid::new_v4().simple());
    run(&format!("CREATE FUNCTION {routine} AS x -> x + 1"))?;
    assert!(
        src.routine_definition("dbhero_test", &routine)?
            .contains(&routine)
    );
    run(&format!("DROP FUNCTION {routine}"))?;
    assert!(
        symbols
            .items
            .iter()
            .any(|s| s.name == "toStartOfHour" && s.visible)
    );
    let graph = diagram::load(
        &src,
        &diagram::Scope::Database,
        &[TableId::new("dbhero_test", &table)],
    )?;
    assert_eq!(graph.nodes[0].columns.len(), 4);
    assert!(graph.nodes[0].columns[0].primary);
    let read = Browse {
        filters: vec![Predicate::new(
            "label".into(),
            Operator::Contains,
            "%;_".into(),
        )],
        ..Default::default()
    }
    .request(&src, &t, 50)?;
    let first = src.page(read, &cancel)?;
    assert_eq!(first.rows.len(), 50);
    assert_eq!(first.rows[0][0], "0");
    assert_eq!(first.rows[0][2], Cell::null());
    assert_eq!(first.temporal(3), Some(Temporal::Date));
    assert!(first.truncated);
    let last = src.page(
        Read {
            offset: 1200,
            ..first.request.clone()
        },
        &cancel,
    )?;
    assert_eq!(last.rows.len(), 1);
    assert_eq!(last.rows[0][0], "1200");
    let dir = tempfile::tempdir()?;
    for format in [Format::Json, Format::Csv, Format::Xlsx] {
        let path = dir.path().join(format!("data.{}", format.extension()));
        let rows = export::Rows::all(src.clone(), last.request.clone());
        assert_eq!(
            export::save(&path, format, rows, &Progress::default())?,
            1201
        );
        assert!(path.metadata()?.len() > 1201);
    }
    let captured = run(&format!("SELECT id FROM {table} ORDER BY id"))?;
    assert!(captured.truncated);
    run(&format!("DROP VIEW {view}"))?;
    run(&format!("DROP TABLE {table}"))?;
    let saved = src.page(
        Read {
            offset: 1200,
            ..captured.request
        },
        &cancel,
    )?;
    assert_eq!(saved.rows[0][0], "1200");
    Ok(())
}

#[test]
#[ignore = "dev/test-clickhouse.sh"]
fn live_isolated_sessions_errors_and_cancellation() -> Result<()> {
    let db = live_source()?;
    let a = Session::default();
    let b = Session::default();
    let run = |sql: &str| execute(&a, &db, sql);
    let raw = run("SELECT 'query' AS tag FORMAT JSONEachRow")?;
    assert_eq!(raw.columns, ["JSONEachRow"]);
    assert!(raw.rows[0][0].contains("query"));
    run("SET max_threads = 3")?;
    assert_eq!(run("SELECT getSetting('max_threads')")?.rows[0][0], "3");
    run("CREATE TEMPORARY TABLE local_test(id UInt64)")?;
    run("INSERT INTO local_test VALUES (7)")?;
    assert_eq!(run("SELECT id FROM local_test")?.rows[0][0], "7");
    assert!(execute(&b, &db, "SELECT id FROM local_test").is_err());
    assert_eq!(
        execute(&b, &db, "SELECT currentDatabase()")?.rows[0][0],
        "dbhero_test"
    );
    run("USE system")?;
    assert_eq!(run("SELECT currentDatabase()")?.rows[0][0], "system");
    assert_eq!(a.status().unwrap().namespace.database, "system");
    assert_eq!(b.status().unwrap().namespace.database, "dbhero_test");
    let sets = a.execute(
        &db,
        &"SELECT 'a;b'; SELECT number FROM numbers(2);".into(),
        &Cancel::default(),
    )?;
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[0].rows[0][0], "a;b");
    let bad = run("SELECT no_such_dbhero_function()").unwrap_err();
    assert!(format!("{bad:#}").contains("no_such_dbhero_function"));
    let cancel = Cancel::default();
    let signal = cancel.clone();
    let start = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        signal.request();
    });
    let result = a.execute(
        &db,
        &"SELECT sleepEachRow(0.1) FROM numbers(100) SETTINGS max_block_size=1".into(),
        &cancel,
    );
    assert!(result.is_err() && cancel.requested(), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_eq!(run("SELECT 17")?.rows[0][0], "17");
    Ok(())
}

#[test]
#[ignore = "dev/test-clickhouse.sh"]
fn live_tls_verifies_the_configured_ca() -> Result<()> {
    let mut o = options(std::env::var("DBHERO_CH_TLS_PORT")?.parse()?);
    let password = std::env::var("DBHERO_CH_PASSWORD")?;
    o.tls = Tls::VerifyFull;
    let check = |o: &Options| -> Result<String> {
        let Source::Driver(p) = Engine::ClickHouse.prepare(o, "dbhero", &password)? else {
            unreachable!()
        };
        p.check()
    };
    assert!(check(&o).is_err());
    o.ca = Some(std::env::var("DBHERO_CH_CA")?.into());
    assert!(check(&o)?.contains("ClickHouse"));
    Ok(())
}
