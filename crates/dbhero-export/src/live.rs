//! Live export checks against the driver fixtures from `dev/test-*.sh`.
use super::{Format, Progress, Rows, save};
use anyhow::{Context, Result};
use dbhero_engine::browse::{Browse, Operator, Predicate};
use dbhero_engine::console::Session;
use dbhero_engine::drivers::Engine;
use dbhero_engine::server::{Options, Tls};
use dbhero_engine::{Cancel, Grid, Read, Source};

fn options(port: u16, database: &str, timeout: (u32, u32)) -> Options {
    Options {
        host: "127.0.0.1".into(),
        port,
        database: database.into(),
        tls: Tls::Disable,
        ca: None,
        connect_timeout: timeout.0,
        statement_timeout: timeout.1,
        windows_auth: false,
        shared_memory: false,
    }
}

fn run(session: &Session, src: &Source, sql: &str) -> Result<Grid> {
    let read = Read {
        limit: 37,
        ..Read::from(sql)
    };
    session
        .execute(src, &read, &Cancel::default())?
        .pop()
        .context("missing grid")
}

fn export_all(
    src: &Source,
    read: Read,
    rows: usize,
    inspect: impl Fn(&std::path::Path, Format),
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    for format in [Format::Json, Format::Csv, Format::Xlsx] {
        let path = tmp.path().join(format!("data.{}", format.extension()));
        let data = Rows::all(src.clone(), read.clone());
        assert_eq!(save(&path, format, data, &Progress::default())?, rows);
        assert!(path.metadata()?.len() > rows as u64);
        inspect(&path, format);
    }
    Ok(())
}

#[test]
#[ignore = "dev/test-redis.sh"]
fn redis_captured_reply_exports_all_rows() -> Result<()> {
    let src = Engine::Redis.prepare(
        &options(
            std::env::var("DBHERO_REDIS_PORT")?.parse()?,
            "4",
            (6, 15000),
        ),
        "dbhero",
        &std::env::var("DBHERO_REDIS_PASSWORD")?,
    )?;
    let console = Session::default();
    let query = |text: &str| run(&console, &src, text);
    let values = (0..1201)
        .map(|i| format!("row:{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    query(&format!("RPUSH data {values}"))?;
    let captured = query("LRANGE data 0 -1")?;
    assert_eq!(captured.rows.len(), 37);
    assert!(captured.truncated);
    query("DEL data")?;
    let last = src.page(
        Read {
            offset: 1200,
            ..captured.request.clone()
        },
        &Cancel::default(),
    )?;
    assert_eq!(last.rows.len(), 1);
    assert_eq!(last.rows[0][0], "row:1200");
    export_all(&src, captured.request.clone(), 1201, |path, format| {
        if matches!(format, Format::Json) {
            let records: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(records.len(), 1201);
            assert_eq!(records[1200][&captured.columns[0]], "row:1200");
        }
    })
}

#[test]
#[ignore = "dev/test-cassandra.sh"]
fn cassandra_paged_rows_export_all_rows() -> Result<()> {
    let src = Engine::Cassandra.prepare(
        &options(
            std::env::var("DBHERO_CQL_PORT")?.parse()?,
            "dbhero_test",
            (10, 20000),
        ),
        "dbhero",
        &std::env::var("DBHERO_CQL_PASSWORD")?,
    )?;
    let console = Session::default();
    let query = |sql: &str| run(&console, &src, sql);
    query("CREATE TABLE series(bucket int, n int, PRIMARY KEY (bucket,n))")?;
    for from in (0..1201).step_by(50) {
        let mut batch = String::from("BEGIN UNLOGGED BATCH\n");
        for n in from..(from + 50).min(1201) {
            batch.push_str(&format!("INSERT INTO series(bucket,n) VALUES (7,{n});\n"));
        }
        batch.push_str("APPLY BATCH;");
        query(&batch)?;
    }
    let table = src.describe("dbhero_test", "series")?;
    let mut req = Browse::filtered(vec![Predicate::new(
        "bucket".into(),
        Operator::Equal,
        "7".into(),
    )])
    .request(&src, &table, 50)?;
    let cancel = Cancel::default();
    for at in [0, 50, 100, 50, 1100, 1150, 1200, 0] {
        req.offset = at;
        let page = src.page(req, &cancel)?;
        assert_eq!(page.rows.len(), (1201 - at).min(50));
        assert_eq!(page.truncated, at < 1200);
        for (i, row) in page.rows.iter().enumerate() {
            assert_eq!(row[1].text, (at + i).to_string());
        }
        req = page.request;
    }
    let captured = query("SELECT n FROM series WHERE bucket=7")?;
    assert!(captured.truncated);
    req.offset = 1100;
    export_all(&src, req.clone(), 1201, |_, _| {})?;
    query("DROP TABLE series")?;
    let snapshot = src.page(
        Read {
            offset: 1200,
            ..captured.request
        },
        &cancel,
    )?;
    assert_eq!(snapshot.rows[0][0], "1200");
    Ok(())
}

#[test]
#[ignore = "dev/test-mongodb.sh"]
fn mongo_captured_cursor_exports_all_documents() -> Result<()> {
    let src = Engine::Mongo.prepare(
        &options(
            std::env::var("DBHERO_MONGO_PORT")?.parse()?,
            "dbhero_test",
            (10, 20000),
        ),
        "dbhero",
        &std::env::var("DBHERO_MONGO_PASSWORD")?,
    )?;
    let console = Session::default();
    let query = |sql: &str| run(&console, &src, sql);
    let mut docs = (0..1201)
        .map(|id| serde_json::json!({"_id":id,"bucket":7}))
        .collect::<Vec<_>>();
    docs[1200]["extra"] = serde_json::json!({"bool":true,"large":i64::MAX,"items":[1,2]});
    query(&format!(
        "db.series.insertMany({})",
        serde_json::to_string(&docs)?
    ))?;
    let t = src.describe("dbhero_test", "series")?;
    let mut req = Browse::filtered(vec![Predicate::new(
        "bucket".into(),
        Operator::Equal,
        "7".into(),
    )])
    .request(&src, &t, 50)?;
    let cancel = Cancel::default();
    for at in [0, 50, 100, 50, 1100, 1150, 1200, 0] {
        req.offset = at;
        let page = src.page(req, &cancel)?;
        assert_eq!(page.rows.len(), (1201 - at).min(50));
        assert_eq!(page.truncated, at < 1200);
        for (i, row) in page.rows.iter().enumerate() {
            assert_eq!(row[0].text, (at + i).to_string());
        }
        req = page.request;
    }
    let captured = query("db.series.find({}).sort({_id:1}).batchSize(37)")?;
    assert!(captured.truncated);
    req.offset = 1100;
    let docs_for_check = docs.clone();
    export_all(&src, req.clone(), 1201, move |path, format| {
        if matches!(format, Format::Json) {
            let records: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(records, docs_for_check);
        }
    })?;
    query("db.series.drop()")?;
    let snapshot = src.page(
        Read {
            offset: 1200,
            ..captured.request
        },
        &cancel,
    )?;
    assert_eq!(snapshot.rows[0][0], "1200");
    assert!(snapshot.rows[0].last().unwrap().contains("extra"));
    Ok(())
}

#[test]
#[ignore = "dev/test-clickhouse.sh"]
fn clickhouse_flags_and_paged_rows_export_all_rows() -> Result<()> {
    let src = Engine::ClickHouse.prepare(
        &options(
            std::env::var("DBHERO_CH_PORT")?.parse()?,
            "dbhero_test",
            (5, 15000),
        ),
        "dbhero",
        &std::env::var("DBHERO_CH_PASSWORD")?,
    )?;
    let session = Session::default();
    let run = |sql: &str| run(&session, &src, sql);
    assert_eq!(run("SELECT currentDatabase()")?.rows[0][0], "dbhero_test");
    let flags = run("SELECT toBool(1) AS enabled, toBool(0) AS disabled")?;
    assert_eq!(flags.rows[0][0].boolean(), Some(true));
    assert_eq!(flags.rows[0][1].boolean(), Some(false));
    let output = tempfile::tempdir()?;
    let path = output.path().join("flags.json");
    save(
        &path,
        Format::Json,
        Rows::all(src.clone(), flags.request),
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
    run(&format!(
        "CREATE TABLE {table} (id UInt64, label String, payload Nullable(String), ts Date, INDEX idx_id id TYPE minmax GRANULARITY 1)
        ENGINE = MergeTree PARTITION BY toYYYYMM(ts) ORDER BY id"
    ))?;
    run(&format!("CREATE VIEW {view} AS SELECT id FROM {table}"))?;
    run(&format!(
        "INSERT INTO {table} SELECT number, concat('a%;_', toString(number)), NULL, today() FROM numbers(1201)"
    ))?;
    let t = src.describe("dbhero_test", &table)?;
    let read = Browse::filtered(vec![Predicate::new(
        "label".into(),
        Operator::Contains,
        "%;_".into(),
    )])
    .request(&src, &t, 50)?;
    let first = src.page(read, &cancel)?;
    assert_eq!(first.rows.len(), 50);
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
    export_all(&src, last.request.clone(), 1201, |_, _| {})?;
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
