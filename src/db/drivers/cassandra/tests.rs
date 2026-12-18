use super::*;
use crate::db::browse::{Browse, Operator, Predicate};

fn options(port: u16) -> Options {
    Options {
        host: "127.0.0.1".into(),
        port,
        database: "dbhero_test".into(),
        tls: Tls::Disable,
        ca: None,
        connect_timeout: 10,
        statement_timeout: 20000,
        windows_auth: false,
        shared_memory: false,
    }
}

#[test]
fn profiles_and_cql_batches() -> Result<()> {
    let driver = Engine::Cassandra;
    let mut o = options(9042);
    o.database.clear();
    assert!(driver.prepare(&o, "", "secret").is_err());
    let src = driver.prepare(&o, "", "")?;
    assert_eq!(src.label(), "system");
    assert_eq!(src.driver(), 9);
    let script = "BEGIN UNLOGGED BATCH INSERT INTO a(id) VALUES(1); // comment\nUPDATE a SET x=';' WHERE id=2; APPLY BATCH; SELECT * FROM a;";
    assert_eq!(context::segments(script, src.dialect()).len(), 2);
    assert_eq!(context::batches(script, src.dialect()).len(), 2);
    assert_eq!(context::segments("CREATE FUNCTION f() RETURNS NULL ON NULL INPUT RETURNS int LANGUAGE java AS $$ return 1; $$; SELECT * FROM t;",src.dialect()).len(),2);
    Ok(())
}

#[test]
fn typed_filters_and_no_implicit_sort() -> Result<()> {
    let src = Engine::Cassandra.prepare(&options(9042), "", "")?;
    let table = Table {
        schema: "ks".into(),
        name: "events".into(),
        primary: vec!["id".into()],
        fields: ["int", "text"]
            .into_iter()
            .zip(["id", "text"])
            .map(|(ty, name)| edit::Field {
                name: name.into(),
                ty: ty.into(),
                nullable: false,
                defaulted: false,
                generated: false,
                editor: edit::Editor::declared(ty),
            })
            .collect(),
        ..Default::default()
    };
    let spec = |id: &str| {
        Browse {
            filters: vec![
                Predicate::new("id".into(), Operator::Equal, id.into()),
                Predicate::new(
                    "text".into(),
                    Operator::Equal,
                    "x'; DROP TABLE events;--".into(),
                ),
            ],
            ..Default::default()
        }
        .request(&src, &table, 50)
    };
    let request = spec("42")?;
    assert!(request.sql.contains("\"id\" = 42"));
    assert!(!request.sql.contains("ORDER BY") && !request.sql.contains("ALLOW FILTERING"));
    assert_eq!(context::segments(&request.sql, src.dialect()).len(), 1);
    assert!(spec("1; USE system").is_err());
    Ok(())
}

#[test]
fn collection_precision_and_nulls() {
    use CqlValue::*;
    let n = num_bigint::BigInt::from(i128::MAX);
    let nested = Tuple(vec![
        Some(Varint(n.into())),
        None,
        Some(Blob(vec![1, 255])),
        Some(Boolean(false)),
    ]);
    assert_eq!(
        value::cell(Some(nested)).text,
        format!("[{},null,\"0x01ff\",false]", i128::MAX)
    );
    let map = Map(vec![(Int(1), Text("one".into()))]);
    assert_eq!(value::cell(Some(map)), r#"[[1,"one"]]"#);
    assert_eq!(value::cell(None), Cell::null());
}

use crate::db::console::Session as Console;
use crate::export::{self, Format, Progress};

fn live_source() -> Result<Source> {
    Engine::Cassandra.prepare(
        &options(std::env::var("DBHERO_CQL_PORT")?.parse()?),
        "dbhero",
        &std::env::var("DBHERO_CQL_PASSWORD")?,
    )
}
fn run(session: &Console, src: &Source, sql: &str) -> Result<Grid> {
    let read = Read {
        limit: 37,
        ..Read::from(sql)
    };
    session
        .execute(src, &read, &Cancel::default())?
        .pop()
        .context("missing grid")
}

#[test]
#[ignore = "dev/test-cassandra.sh"]
fn live_authentication_tls_and_hostname_verification() -> Result<()> {
    let password = std::env::var("DBHERO_CQL_PASSWORD")?;
    let mut o = options(std::env::var("DBHERO_CQL_PORT")?.parse()?);
    let check = |o: &Options, password: &str| -> Result<String> {
        let Source::Driver(p) = Engine::Cassandra.prepare(o, "dbhero", password)? else {
            unreachable!()
        };
        p.check()
    };
    assert!(check(&o, "invalid").is_err());
    assert!(check(&o, &password)?.contains("Cassandra"));
    o.tls = Tls::Require;
    assert!(check(&o, &password)?.contains("Cassandra"));
    o.tls = Tls::VerifyFull;
    assert!(check(&o, &password).is_err());
    o.ca = Some(std::env::var("DBHERO_CQL_CA")?.into());
    assert!(
        check(&o, &password).is_err(),
        "certificate covers localhost, not its IP"
    );
    o.host = "localhost".into();
    assert!(check(&o, &password)?.contains("Cassandra"));
    Ok(())
}

#[test]
#[ignore = "dev/test-cassandra.sh"]
fn live_catalog_sessions_and_server_errors() -> Result<()> {
    let src = live_source()?;
    let a = Console::default();
    let b = Console::default();
    let query = |sql: &str| run(&a, &src, sql);
    query("CREATE TYPE address (street text, postcode int)")?;
    query(
        "CREATE TABLE notes (team text, seq int, label text, home frozen<address>, tags set<text>, payload blob, price decimal, PRIMARY KEY(team,seq)) WITH CLUSTERING ORDER BY(seq DESC) AND comment='desk'",
    )?;
    query("CREATE INDEX notes_label ON notes(label)")?;
    let empty = query("SELECT * FROM notes")?;
    assert!(empty.rows.is_empty());
    assert_eq!(empty.columns.len(), 7);
    query(
        "INSERT INTO notes(team,seq,label,home,tags,payload,price) VALUES('west',1,'a; b',{street:'Main',postcode:123},{'blue','red'},0x00ff,1234567890123456789.0123)",
    )?;
    let grid = query("SELECT label,home,tags,payload,price FROM notes WHERE team='west'")?;
    assert_eq!(grid.rows[0][0], "a; b");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&grid.rows[0][1])?["street"],
        "Main"
    );
    assert_eq!(grid.rows[0][2], r#"["blue","red"]"#);
    assert_eq!(grid.rows[0][3], Cell::binary(&[0, 255]));
    assert_eq!(grid.rows[0][4], "1234567890123456789.0123");
    let cat = src.catalog()?;
    assert!(cat.siblings.iter().any(|ks| ks == "system"));
    assert!(cat.tables.iter().any(|t| t.name == "notes" && !t.loaded));
    let table = src.describe("dbhero_test", "notes")?;
    assert_eq!(table.primary, ["team", "seq"]);
    assert_eq!(table.comment, "desk");
    let types = src.objects("dbhero_test", Category::Types, 0)?;
    let address = types
        .object(0, "dbhero_test", Category::Types)
        .context("missing user-defined type")?;
    assert!(address.definition(&src)?.contains("CREATE TYPE"));
    assert!(table.ddl.contains("CREATE TABLE"), "{}", table.ddl);
    assert!(
        table
            .groups
            .iter()
            .any(|g| g.title == IDX && g.items[0].0 == "notes_label")
    );
    assert!(
        src.objects("dbhero_test", Category::Types, 0)?
            .items
            .iter()
            .any(|(name, _)| name == "address")
    );
    assert!(
        src.symbols()?
            .items
            .iter()
            .any(|s| s.name == "address" && s.kind == symbols::Kind::Type)
    );
    let cols = src.editor_columns(&[("dbhero_test".into(), "notes".into())])?;
    assert_eq!(cols[0].len(), 7);
    let hits = src.search_catalog("pric", 0, &Cancel::default())?;
    assert!(hits.hits.iter().any(|h| h.table() == Some("notes")));
    let diagram = diagram::load(
        &src,
        &diagram::Scope::Database,
        &[TableId::new("dbhero_test", "notes")],
    )?;
    assert_eq!(
        diagram.nodes[0]
            .columns
            .iter()
            .filter(|c| c.primary)
            .count(),
        2
    );
    query("UPDATE notes SET label='new' WHERE team='west' AND seq=1")?;
    query("USE system")?;
    assert_eq!(a.status().unwrap().namespace.database, "system");
    assert!(query("SELECT * FROM notes").is_err());
    assert_eq!(run(&b, &src, "SELECT label FROM notes")?.rows[0][0], "new");
    assert_eq!(b.status().unwrap().namespace.database, "dbhero_test");
    assert_eq!(src.catalog()?.namespace.database, "dbhero_test");
    query("USE dbhero_test")?;
    query("DELETE FROM notes WHERE team='west'")?;
    assert!(query("SELECT * FROM notes")?.rows.is_empty());
    query("DROP TABLE notes")?;
    query("DROP TYPE address")?;
    Ok(())
}

#[test]
#[ignore = "dev/test-cassandra.sh"]
fn live_native_paging_snapshot_and_export() -> Result<()> {
    let src = live_source()?;
    let console = Console::default();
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
    let mut req = Browse {
        filters: vec![Predicate::new("bucket".into(), Operator::Equal, "7".into())],
        ..Default::default()
    }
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
    let tmp = tempfile::tempdir()?;
    req.offset = 1100;
    for format in [Format::Json, Format::Csv, Format::Xlsx] {
        let path = tmp.path().join(format!("data.{}", format.extension()));
        let rows = export::Rows::all(src.clone(), req.clone());
        assert_eq!(
            export::save(&path, format, rows, &Progress::default())?,
            1201
        );
        assert!(path.metadata()?.len() > 1201);
    }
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
