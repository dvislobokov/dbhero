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
fn profiles_commands_and_document_keys() -> Result<()> {
    let driver = Engine::Mongo;
    let mut o = options(27017);
    o.database.clear();
    assert!(driver.prepare(&o, "", "secret").is_err());
    let src = driver.prepare(&o, "", "")?;
    assert_eq!(src.driver(), 5);
    assert_eq!(src.label(), "test");
    let other = driver.prepare_with_auth(&o, "a", "b", "accounts")?;
    let Source::Driver(p) = other.in_database("shop")? else {
        unreachable!()
    };
    assert_eq!(p.auth_source, "accounts");
    let t = Table {
        schema: "test".into(),
        name: "odd.\\name\";d".into(),
        ..Default::default()
    };
    let generated = src.select(&t);
    assert_eq!(context::segments(&generated, Dialect::Mongo).len(), 1);
    let parse::Action::Command { database, command } = parse::parse(&generated)? else {
        unreachable!()
    };
    assert_eq!(database.as_deref(), Some("test"));
    assert_eq!(command.get_str("find")?, t.name);
    let request = Browse {
        order: Some(("balance".into(), true)),
        filters: vec![
            Predicate::new("x".into(), Operator::Contains, "x.*\";".into()),
            Predicate::new("y".into(), Operator::Equal, "true".into()),
        ],
        ..Default::default()
    }
    .request(&src, &t, 50)?;
    let parse::Action::Command { command, .. } = parse::parse(&request.sql)? else {
        unreachable!()
    };
    assert_eq!(
        command
            .get_document("sort")?
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["balance", "_id"]
    );
    let and = command.get_document("filter")?.get_array("$and")?;
    assert_eq!(and[0], Bson::Document(doc! {"x":{"$regex":"x\\.\\*\";"}}));
    assert_eq!(and[1], Bson::Document(doc! {"y":{"$eq":true}}));
    let malicious = Browse {
        filters: vec![Predicate::new(
            "$where".into(),
            Operator::Equal,
            "foo".into(),
        )],
        ..Default::default()
    };
    assert!(malicious.request(&src, &t, 50).is_err());
    Ok(())
}

#[test]
fn documents_preserve_missing_fields_and_server_errors() -> Result<()> {
    let row = doc! {"Document":true,"nested":[{"k":42}], "total":i64::MAX,"item":Bson::Null};
    let fields = value::fields(&row);
    let header = value::header(&fields);
    assert_eq!(header.last().unwrap(), "Document (2)");
    let a = value::cells(&fields, row);
    assert_eq!(a[0].boolean(), Some(true));
    assert_eq!(a[2].text, i64::MAX.to_string());
    let b = value::cells(&fields, doc! {"extra":true});
    assert_eq!(b[0].kind, Kind::Null);
    assert_eq!(b.last().unwrap().kind, Kind::Document);
    assert_eq!(b.last().unwrap().text, r#"{"extra":true}"#);
    for row in [
        doc! {"ok":1,"writeErrors":[{"code":11000,"errmsg":"duplicate"}]},
        doc! {"ok":1,"writeConcernError":{"code":64,"errmsg":"acknowledgment timeout"}},
    ] {
        assert!(check_write(&row).is_err());
    }
    Ok(())
}

use crate::db::console::Session as Console;
use crate::export::{self, Format, Progress};

fn live_source() -> Result<Source> {
    Engine::Mongo.prepare(
        &options(std::env::var("DBHERO_MONGO_PORT")?.parse()?),
        "dbhero",
        &std::env::var("DBHERO_MONGO_PASSWORD")?,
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
#[ignore = "dev/test-mongodb.sh"]
fn live_authentication_tls_and_hostname_verification() -> Result<()> {
    let password = std::env::var("DBHERO_MONGO_PASSWORD")?;
    let mut o = options(std::env::var("DBHERO_MONGO_PORT")?.parse()?);
    let check = |o: &Options, password: &str| -> Result<String> {
        let Source::Driver(p) = Engine::Mongo.prepare(o, "dbhero", password)? else {
            unreachable!()
        };
        p.check()
    };
    assert!(check(&o, "invalid").is_err());
    assert!(check(&o, &password)?.contains("Mongo"));
    o.tls = Tls::Require;
    assert!(check(&o, &password)?.contains("Mongo"));
    o.tls = Tls::VerifyFull;
    assert!(check(&o, &password).is_err());
    o.ca = Some(std::env::var("DBHERO_MONGO_CA")?.into());
    assert!(
        check(&o, &password).is_err(),
        "certificate covers localhost, not its IP"
    );
    o.host = "localhost".into();
    assert!(check(&o, &password)?.contains("Mongo"));
    Ok(())
}

#[test]
#[ignore = "dev/test-mongodb.sh"]
fn live_commands_catalog_and_transactions() -> Result<()> {
    let src = live_source()?;
    let (a, b) = (Console::default(), Console::default());
    let query = |text: &str| run(&a, &src, text);
    query("db.createCollection('notes')")?;
    assert!(query("db.notes.find({})")?.rows.is_empty());
    assert_eq!(query("db.notes.countDocuments({})")?.rows[0][0], "0");
    query("db.notes.createIndex({label:1, team:-1},{name:'by_label',unique:true})")?;
    query(
        "db.notes.insertOne({_id:1,label:'x;y',team:'ops',date:ISODate('2026-01-02T03:04:05Z'),price:NumberDecimal('100.01'),nested:{ids:[1,2]},owner:ObjectId('64b000000000000000000001')})",
    )?;
    let dup = query("db.notes.insertOne({_id:1})")
        .err()
        .context("missing duplicate error")?;
    assert!(format!("{dup:#}").contains("11000"), "{dup:#}");
    let grid = query("db.notes.findOne({team:'ops'})")?;
    let json: serde_json::Value = serde_json::from_str(grid.rows[0].last().unwrap())?;
    assert_eq!(json["price"]["$numberDecimal"], "100.01");
    assert_eq!(json["nested"]["ids"][1], 2);
    assert_eq!(json["owner"]["$oid"], "64b000000000000000000001");
    assert!(
        json["date"]["$date"]
            .as_str()
            .unwrap()
            .starts_with("2026-01-02")
    );
    query("db.createCollection('ops',{viewOn:'notes',pipeline:[{$match:{team:'ops'}}]})")?;
    query("db.getSiblingDB('shop').probe.insertOne({_id:1})")?;
    let cat = src.catalog()?;
    assert!(cat.siblings.iter().any(|d| d == "shop"));
    assert!(cat.tables.iter().any(|t| t.name == "notes" && !t.loaded));
    assert!(cat.tables.iter().any(|t| t.name == "ops" && t.view));
    let t = src.describe("dbhero_test", "notes")?;
    assert_eq!(t.primary, ["_id"]);
    assert!(t.ddl.contains("by_label"), "{}", t.ddl);
    assert!(
        t.groups
            .iter()
            .any(|g| g.title == IDX && g.items.iter().any(|(i, _)| i == "by_label"))
    );
    assert!(
        t.fields
            .iter()
            .any(|f| f.name == "price" && f.ty == "decimal")
    );
    let view = src.describe("dbhero_test", "ops")?;
    assert!(view.view && view.fields.iter().any(|f| f.name == "team"));
    assert_eq!(query("db.ops.findOne({team:'ops'})")?.rows.len(), 1);
    assert!(
        src.search_catalog("not", 0, &Cancel::default())?
            .hits
            .iter()
            .any(|h| h.table() == Some("notes"))
    );
    assert!(!src.editor_columns(&[("dbhero_test".into(), "notes".into())])?[0].is_empty());
    let graph = diagram::load(
        &src,
        &diagram::Scope::Database,
        &[TableId::new("dbhero_test", "notes")],
    )?;
    assert!(
        graph.nodes[0]
            .columns
            .iter()
            .any(|c| c.primary && c.name == "_id")
    );
    query("session.startTransaction()")?;
    assert!(a.status().unwrap().transaction);
    query("db.notes.updateOne({_id:1},{$set:{team:'dev'}})")?;
    assert_eq!(query("db.notes.find({team:'dev'})")?.rows.len(), 1);
    assert_eq!(run(&b, &src, "db.notes.find({team:'ops'})")?.rows.len(), 1);
    query("session.abortTransaction()")?;
    assert_eq!(query("db.notes.find({team:'ops'})")?.rows.len(), 1);
    query("session.startTransaction()")?;
    query("db.notes.updateMany({},{$set:{team:'qa'}})")?;
    query("session.commitTransaction()")?;
    assert!(!a.status().unwrap().transaction);
    assert_eq!(run(&b, &src, "db.notes.find({team:'qa'})")?.rows.len(), 1);
    assert_eq!(
        query("db.notes.aggregate([{$match:{team:'qa'}},{$count:'n'}])")?.rows[0][0],
        "1"
    );
    assert_eq!(
        query("db.notes.countDocuments({team:'qa'})")?.rows[0][0],
        "1"
    );
    query("db.notes.find({team:'qa'}).explain('executionStats')")?;
    query("use shop")?;
    assert_eq!(a.status().unwrap().namespace.database, "shop");
    assert_eq!(query("db.getName()")?.rows[0][0], "shop");
    assert_eq!(run(&b, &src, "db.getName()")?.rows[0][0], "dbhero_test");
    assert_eq!(query("{find:'probe',filter:{_id:1}}")?.rows.len(), 1);
    query("db.probe.deleteOne({_id:1})")?;
    assert!(query("db.probe.find()")?.rows.is_empty());
    assert_eq!(
        query("db.orders.find({status:'paid'}).sort({placed:-1}).limit(20)")?
            .rows
            .len(),
        1
    );
    let order = src.in_database("shop")?.describe("shop", "orders")?;
    assert!(order.groups.iter().any(|g| g.title == CHECK));
    assert!(query("db.runCommand({notAnActualCommand:1})").is_err());
    assert_eq!(src.catalog()?.namespace.database, "dbhero_test");
    Ok(())
}

#[test]
#[ignore = "dev/test-mongodb.sh"]
fn live_cursor_paging_export_and_heterogeneous_documents() -> Result<()> {
    let src = live_source()?;
    let console = Console::default();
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
    let mut req = Browse {
        filters: vec![Predicate::new("bucket".into(), Operator::Equal, "7".into())],
        ..Default::default()
    }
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
        if matches!(format, Format::Json) {
            let records: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(path)?)?;
            assert_eq!(records, docs);
        }
    }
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
