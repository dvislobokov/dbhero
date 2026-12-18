use super::*;
use crate::db::console::Session as Console;
use crate::export::{self, Format, Progress};
use std::time::{Duration, Instant};

fn options(port: u16, database: &str) -> Options {
    Options {
        host: "127.0.0.1".into(),
        port,
        database: database.into(),
        tls: Tls::Disable,
        ca: None,
        connect_timeout: 6,
        statement_timeout: 15000,
        windows_auth: false,
        shared_memory: false,
    }
}

#[test]
fn profiles_default_to_zero_and_reject_invalid_databases() -> Result<()> {
    let source = Engine::Redis.prepare(&options(6379, ""), "", "")?;
    assert_eq!(source.dialect(), Dialect::Redis);
    assert_eq!(source.label(), "0");
    assert_eq!(source.endpoint(), "127.0.0.1:6379");
    assert_eq!(source.in_database("02")?.label(), "2");
    for id in [
        "-1",
        "+1",
        "1.5",
        "prod",
        "0/2",
        "2147483648",
        "1\nGET secret",
    ] {
        assert!(source.in_database(id).is_err());
    }
    let Source::Driver(p) = source else {
        unreachable!()
    };
    assert!(p.user.is_empty());
    assert!(p.password.is_empty());
    Ok(())
}

#[test]
fn server_errors_keep_their_redis_codes_and_messages() -> Result<()> {
    for message in [
        "EXECABORT Transaction discarded because of previous errors.",
        "WRONGTYPE Operation against a key holding the wrong kind of value",
        "NOPERM access denied",
        "ERR",
    ] {
        let wire = format!("-{message}\r\n");
        let value = redis::parse_redis_value(wire.as_bytes())?;
        assert_eq!(checked(value.clone()).unwrap_err().to_string(), message);
        assert_eq!(reply::cell(value).text, message);
    }
    Ok(())
}

#[test]
fn typed_replies_preserve_nil_binary_and_nested_values() {
    use reply::{cell, nested};
    assert_eq!(cell(Value::Nil).kind, Kind::Null);
    assert_eq!(cell(Value::BulkString(vec![])).kind, Kind::Text);
    assert_eq!(cell(Value::BulkString(vec![0, 255])).text, "0x00ff");
    assert_eq!(cell(Value::Int(-12)).kind, Kind::Number);
    assert_eq!(cell(Value::Boolean(true)).kind, Kind::Bool);
    let response = Value::Array(vec![
        Value::Nil,
        Value::Int(7),
        Value::Array(vec![Value::Okay, Value::BulkString(vec![255])]),
    ]);
    assert_eq!(
        nested(response),
        serde_json::json!([null, 7, ["OK", "0xff"]])
    );
}

fn live_source(user: &str, database: &str) -> Result<Source> {
    Engine::Redis.prepare(
        &options(std::env::var("DBHERO_REDIS_PORT")?.parse()?, database),
        user,
        &std::env::var("DBHERO_REDIS_PASSWORD")?,
    )
}
fn run(c: &Console, src: &Source, text: &str) -> Result<Grid> {
    let read = Read {
        limit: 37,
        ..Read::from(text)
    };
    c.execute(src, &read, &Cancel::default())?
        .pop()
        .context("missing grid")
}

#[test]
#[ignore = "dev/test-redis.sh"]
fn live_authentication_tls_and_hostname_verification() -> Result<()> {
    let password = std::env::var("DBHERO_REDIS_PASSWORD")?;
    let mut o = options(std::env::var("DBHERO_REDIS_PORT")?.parse()?, "0");
    let check = |o: &Options, user: &str, password: &str| -> Result<String> {
        let Source::Driver(p) = Engine::Redis.prepare(o, user, password)? else {
            unreachable!()
        };
        p.check()
    };
    assert!(check(&o, "dbhero", "invalid").is_err());
    assert!(check(&o, "", "").is_err());
    assert!(check(&o, "dbhero", &password)?.contains("Redis"));
    assert!(check(&o, "", &password)?.contains("Redis"));
    o.port = std::env::var("DBHERO_REDIS_TLS_PORT")?.parse()?;
    o.tls = Tls::Require;
    assert!(check(&o, "dbhero", &password)?.contains("Redis"));
    o.tls = Tls::VerifyFull;
    assert!(check(&o, "dbhero", &password).is_err());
    o.ca = Some(std::env::var("DBHERO_REDIS_CA")?.into());
    assert!(
        check(&o, "dbhero", &password).is_err(),
        "certificate covers localhost only"
    );
    o.host = "localhost".into();
    assert!(check(&o, "dbhero", &password)?.contains("Redis"));
    Ok(())
}

#[test]
#[ignore = "dev/test-redis.sh"]
fn live_watch_abort_and_exec_errors_keep_the_console_in_sync() -> Result<()> {
    let src = live_source("dbhero", "0")?;
    let (a, b) = (Console::default(), Console::default());
    let query = |cmd: &str| run(&a, &src, cmd);

    // A conflicting write cancels the entire transaction, including SELECT.
    query("SET watch:conflict original")?;
    query("WATCH watch:conflict")?;
    query("MULTI")?;
    query("SET watch:conflict in-transaction")?;
    query("SELECT 1")?;
    run(&b, &src, "SET watch:conflict changed-by-peer")?;
    assert_eq!(query("EXEC")?.rows[0][0].kind, Kind::Null);
    let status = a.status().unwrap();
    assert!(!status.transaction);
    assert_eq!(status.namespace.database, "0");
    assert_eq!(query("GET watch:conflict")?.rows[0][0], "changed-by-peer");

    // An error while queuing also aborts EXEC and must clear queued switches.
    query("MULTI")?;
    query("SELECT 2")?;
    assert!(query("SET only-a-key").is_err());
    let err = query("EXEC").unwrap_err();
    assert!(format!("{err:#}").contains("EXECABORT"), "{err:#}");
    assert!(!a.status().unwrap().transaction);
    assert_eq!(a.status().unwrap().namespace.database, "0");

    // An error in one executed slot does not roll back subsequent commands.
    query("MULTI")?;
    query("HGETALL watch:conflict")?;
    query("SELECT 1")?;
    query("SET watch:result committed")?;
    let result = query("EXEC")?;
    assert!(result.rows[0][0].text.contains("WRONGTYPE"));
    assert_eq!(result.rows[1][0], "OK");
    assert_eq!(result.rows[2][0], "OK");
    assert_eq!(a.status().unwrap().namespace.database, "1");
    assert_eq!(query("GET watch:result")?.rows[0][0], "committed");
    assert_eq!(b.status().unwrap().namespace.database, "0");
    Ok(())
}

#[test]
#[ignore = "dev/test-redis.sh"]
fn live_commands_sessions_and_cancellation() -> Result<()> {
    let src = live_source("dbhero", "0")?;
    let (a, b) = (Console::default(), Console::default());
    let query = |text: &str| run(&a, &src, text);
    assert_eq!(query("PING")?.rows[0][0], "PONG");
    let sets = a.execute(
        &src,
        &Read::from("SET session:key 'x;y'\nGET session:key;PING"),
        &Cancel::default(),
    )?;
    assert_eq!(sets.len(), 3);
    assert_eq!(sets[1].rows[0][0], "x;y");
    query("SELECT 1")?;
    assert_eq!(a.status().unwrap().namespace.database, "1");
    assert_eq!(query("GET session:key")?.rows[0][0].kind, Kind::Null);
    assert_eq!(run(&b, &src, "GET session:key")?.rows[0][0], "x;y");
    assert_eq!(b.status().unwrap().namespace.database, "0");
    query("MULTI")?;
    assert!(a.status().unwrap().transaction);
    assert_eq!(query("SELECT 2")?.rows[0][0], "QUEUED");
    query("SET session:key ignored")?;
    query("DISCARD")?;
    assert!(!a.status().unwrap().transaction);
    assert_eq!(a.status().unwrap().namespace.database, "1");
    query("MULTI")?;
    query("SELECT 2")?;
    query("GET session:key")?;
    query("SET session:key hello")?;
    let results = query("EXEC")?;
    assert_eq!(results.rows[1][0].kind, Kind::Null);
    assert_eq!(results.rows[2][0], "OK");
    assert!(!a.status().unwrap().transaction);
    assert_eq!(a.status().unwrap().namespace.database, "2");
    assert_eq!(query("GET session:key")?.rows[0][0], "hello");
    assert!(query("SELECT 99999").is_err());
    assert_eq!(a.status().unwrap().namespace.database, "2");
    let error = query("HGETALL session:key").unwrap_err();
    assert!(format!("{error:#}").contains("WRONGTYPE"), "{error:#}");
    assert_eq!(query("PING")?.rows[0][0], "PONG");
    query("SET binary \"\\xff\\x00\"")?;
    assert_eq!(query("GET binary")?.rows[0][0], "0xff00");
    query("SET empty \"\"")?;
    let values = query("MGET empty missing binary")?;
    assert_eq!(values.rows[0][1].kind, Kind::Text);
    assert_eq!(values.rows[1][1].kind, Kind::Null);
    assert_eq!(values.rows[2][1].kind, Kind::Binary);
    let cancel = Cancel::default();
    let signal = cancel.clone();
    let start = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        signal.request();
    });
    let result = a.execute(&src, &Read::from("BLPOP blocking 0"), &cancel);
    assert!(result.is_err() && cancel.requested(), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(8));
    assert!(a.status().is_none());
    assert_eq!(query("PING")?.rows[0][0], "PONG");
    assert_eq!(a.status().unwrap().namespace.database, "0");
    Ok(())
}

#[test]
#[ignore = "dev/test-redis.sh"]
fn live_scan_types_ttl_acl_and_literal_search() -> Result<()> {
    let src = live_source("dbhero", "3")?;
    let console = Console::default();
    let query = |text: &str| run(&console, &src, text);
    for cmd in [
        "SET user:42 Alice EX 600",
        "HSET hash a one b two",
        "RPUSH list head tail",
        "SADD set first second",
        "ZADD zset 1 a 4 b",
        "XADD stream 1-0 name Bob",
        "SET \"star*?[]:id\" foo",
        "SET \"starZ:id\" bar",
        "SET \"\\xff\\x00\" baz",
        "SET \"\" blank",
    ] {
        query(cmd)?;
    }
    assert_eq!(query("HGETALL hash")?.columns.len(), 2);
    assert_eq!(query("HMGET hash a b")?.rows[1][1], "two");
    assert_eq!(query("ZRANGE zset 0 1 WITHSCORES")?.rows[1][1], "4");
    assert_eq!(query("XRANGE stream - + COUNT 10")?.rows[0][0], "1-0");
    assert_eq!(query("HSCAN hash 0 COUNT 10")?.columns.len(), 3);
    assert_eq!(query("SSCAN set 0 COUNT 10")?.columns.len(), 2);
    assert_eq!(query("ZSCAN zset 0 COUNT 10")?.columns.len(), 3);
    assert!(query("KEYS *").is_err());
    assert!(query("CONFIG GET databases").is_err());
    let cat = src.catalog()?;
    assert_eq!(cat.schemas, ["3"]);
    assert!(cat.tables.is_empty());
    let group = src.objects("3", Category::RedisKeys, 0)?;
    let entries = group.items.into_iter().collect::<BTreeMap<_, _>>();
    assert_eq!(entries.len(), 10);
    assert!(entries["user:42"].starts_with("string · 5 B · TTL "));
    assert!(!entries["user:42"].contains('∞'));
    for ty in ["hash", "list", "set", "zset", "stream"] {
        assert!(entries[ty].starts_with(ty));
    }
    assert!(entries.contains_key("\"\\xff\\x00\""));
    assert!(entries.contains_key("\"\""));
    let cancel = Cancel::default();
    let hits = src.search_catalog("star*?[", 0, &cancel)?;
    assert_eq!(hits.hits.len(), 1);
    assert_eq!(hits.hits[0].name, "star*?[]:id");
    assert_eq!(hits.hits[0].kind, search::Kind::RedisKey);
    let Source::Driver(p) = &src else {
        unreachable!()
    };
    assert_eq!(p.visible_keys(None), ["star*?[]:id"]);
    assert!(p.visible_keys(Some("2")).is_empty());
    assert_eq!(p.visible_keys(Some("3")), ["star*?[]:id"]);
    let empty = src.search_catalog("missing:prefix", 0, &cancel)?;
    assert!(empty.hits.is_empty());
    assert!(p.visible_keys(None).is_empty());
    let restricted = live_source("restricted", "3")?;
    assert!(restricted.catalog()?.siblings.is_empty());
    assert_eq!(
        restricted.objects("3", Category::RedisKeys, 0)?.items.len(),
        10
    );
    let records = (0..135)
        .map(|i| format!("block:{i} {i}"))
        .collect::<Vec<_>>()
        .join(" ");
    query(&format!("MSET {records}"))?;
    let mut keys = BTreeSet::new();
    for page in 0..3 {
        let group = src.objects("3", Category::RedisKeys, page)?;
        assert_eq!(group.more, page != 2);
        for (k, _) in group.items {
            keys.insert(k);
        }
    }
    assert_eq!(keys.len(), 145);
    assert_eq!(src.objects("3", Category::RedisKeys, 1)?.items.len(), 64);
    let mut filtered = BTreeSet::new();
    for page in 0..3 {
        let hits = src.search_catalog("block:", page, &cancel)?;
        assert_eq!(hits.more, page != 2);
        filtered.extend(hits.hits.into_iter().map(|h| h.name));
    }
    assert_eq!(filtered.len(), 135);
    Ok(())
}

#[test]
#[ignore = "dev/test-redis.sh"]
fn live_export_uses_the_captured_reply() -> Result<()> {
    let src = live_source("dbhero", "4")?;
    let console = Console::default();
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
    let tmp = tempfile::tempdir()?;
    for format in [Format::Json, Format::Csv, Format::Xlsx] {
        let path = tmp.path().join(format!("data.{}", format.extension()));
        let rows = export::Rows::all(src.clone(), captured.request.clone());
        assert_eq!(
            export::save(&path, format, rows, &Progress::default())?,
            1201
        );
        assert!(path.metadata()?.len() > 1201);
        if matches!(format, Format::Json) {
            let records: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(path)?)?;
            assert_eq!(records.len(), 1201);
            assert_eq!(records[1200][&captured.columns[0]], "row:1200");
        }
    }
    Ok(())
}
