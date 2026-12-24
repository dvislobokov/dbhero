//! Optional integration tests. See dev/fixtures for the isolated lab databases.
use super::server::{Engine, Options, Tls};
use super::*;
#[cfg(test)]
mod console;

fn port(name: &str, default: u16) -> Result<u16> {
    let Some(value) = std::env::var_os(name) else {
        return Ok(default);
    };
    let port = value
        .to_string_lossy()
        .parse::<u16>()
        .with_context(|| format!("Invalid {name}"))?;
    ensure!(port > 0, "Invalid {name}");
    Ok(port)
}

pub fn network(engine: Engine) -> Result<Source> {
    let ms = engine == Engine::Ms;
    let host = if ms {
        std::env::var("DBHERO_TDS_HOST").unwrap_or_else(|_| "127.0.0.1".into())
    } else {
        std::env::var("DBHERO_TEST_HOST")?
    };
    let port = match engine {
        Engine::Ms => port("DBHERO_TDS_PORT", 21433)?,
        Engine::Maria => port("DBHERO_MARIA_PORT", 23307)?,
        Engine::Mysql => port("DBHERO_MYSQL_PORT", 23306)?,
    };
    let o = Options {
        host,
        port,
        database: std::env::var("DBHERO_TEST_DB")?,
        tls: Tls::Require,
        ca: None,
        connect_timeout: 6,
        statement_timeout: 15000,
        windows_auth: false,
        shared_memory: false,
    };
    o.prepare(engine, "dbhero", &std::env::var("DBHERO_PASSWORD")?)
}
pub fn postgres() -> Result<Source> {
    pg::Options {
        host: std::env::var("DBHERO_TEST_HOST")?,
        port: port("DBHERO_PG_PORT", 25432)?,
        db: std::env::var("DBHERO_TEST_DB")?,
        user: "dbhero".into(),
        password: std::env::var("DBHERO_PASSWORD")?,
        mode: pg::Mode::Disable,
        statement_timeout: 15000,
        ..Default::default()
    }
    .prepare()
}

#[cfg(test)]
fn search_prefix(source: &Source, schema: &str, tables: &[Table]) -> Result<()> {
    use search::Kind;
    let cancel = Cancel::default();
    let find = |prefix| source.search_catalog(prefix, 0, &cancel);
    let customers = find("CusToM")?;
    for (name, kind) in [
        ("customers", Kind::Table),
        ("customer_names", Kind::View),
        ("customer_id", Kind::Column("orders".into())),
    ] {
        let hit = customers
            .hits
            .iter()
            .find(|h| h.name == name && h.kind == kind && h.schema == schema)
            .unwrap_or_else(|| panic!("missing {schema}.{name} in {:?}", customers.hits));
        let index = hit.table_index(tables).unwrap();
        assert_eq!(tables[index].schema, schema);
        assert_eq!(tables[index].name, hit.table().unwrap());
    }
    let routines = find("qa_")?;
    for (prefix, kind) in [
        ("qa_inc", catalog::Category::Functions),
        ("qa_list", catalog::Category::Procedures),
    ] {
        assert!(
            routines
                .hits
                .iter()
                .any(|h| h.name.starts_with(prefix) && h.kind == Kind::Routine(kind)),
            "missing {prefix} in {:?}",
            routines.hits
        );
    }
    if source.pg() {
        assert!(routines.hits.iter().all(|h| h.name != "qa_restricted"));
        let overloaded = routines
            .hits
            .iter()
            .filter(|h| h.name.starts_with("qa_over("))
            .collect::<Vec<_>>();
        assert_eq!(overloaded.len(), 2);
        for hit in overloaded {
            let body = hit.object().unwrap().definition(source)?;
            assert!(
                body.contains(if hit.name.contains("integer") {
                    "from_int"
                } else {
                    "from_text"
                }),
                "{body}"
            );
        }
        let first = source.search_catalog("pg_", 0, &cancel)?;
        let second = source.search_catalog("pg_", 1, &cancel)?;
        assert!(first.more && first.hits.len() == catalog::PAGE_SIZE);
        assert!(!second.hits.is_empty());
        assert!(second.hits.iter().all(|h| !first.hits.contains(h)));
    }
    for literal in ["' OR 1=1 --", "cust%mer", "cust_mer", "cus[t]"] {
        assert!(find(literal)?.hits.is_empty(), "{literal}");
    }
    Ok(())
}

#[cfg(test)]
fn run(source: Source, schema: &str, categories: &[catalog::Category]) -> Result<()> {
    if let Source::Server(p) = &source {
        assert!(!p.check()?.is_empty());
    }
    let catalog = source.catalog()?;
    search_prefix(&source, schema, &catalog.tables)?;
    let (sender, mut pages) = tokio::sync::mpsc::unbounded_channel();
    let query = Read {
        sql: format!(
            "SELECT id FROM {} ORDER BY id",
            source.table_name(schema, "customers")
        ),
        limit: 7,
        ..Default::default()
    };
    let result = super::console::Session::default().execute_streaming(
        &source,
        &query,
        &Cancel::default(),
        Some(super::console::FirstPages { base: 0, sender }),
    )?;
    let (ordinal, first) = pages.try_recv()?;
    assert_eq!(ordinal, 0);
    assert_eq!(first.rows.len(), 7);
    assert_eq!(first.rows[6][0], "7");
    assert!(first.request.snapshot.is_none() && result[0].truncated && pages.try_recv().is_err());
    assert!(std::sync::Arc::ptr_eq(&result[0].rows[0], &first.rows[0]));
    let mut last = result[0].request.clone();
    last.offset = 1204;
    assert_eq!(source.page(last, &Cancel::default())?.rows[0][0], "1205");
    assert!(!catalog.siblings.contains(&source.label()));
    assert_eq!(source.in_database(&source.label())?.label(), source.label());
    assert_eq!(catalog.namespace.current.as_deref(), Some(schema));
    if matches!(source,Source::Server(ref p) if p.engine==Engine::Ms) {
        assert!(
            catalog
                .tables
                .iter()
                .any(|t| t.schema == "archive" && t.name == "orders")
        );
    }
    let table = catalog
        .tables
        .iter()
        .find(|t| t.schema == schema && t.name == "customers")
        .unwrap();
    let view = catalog
        .tables
        .iter()
        .find(|t| t.schema == schema && t.name == "customer_names")
        .unwrap();
    assert!(view.view);
    let qualified = source.table_name(schema, &table.name);
    let meta = source.describe(schema, "customers")?;
    assert_eq!(meta.primary, ["id"]);
    for key in [COL, IDX, KEY, REFS] {
        assert!(meta.groups.iter().any(|g| g.title == key), "{key}");
    }
    let orders = source.describe(schema, "orders")?;
    assert!(orders.links.iter().any(|l| !l.incoming
        && l.table == "customers"
        && l.columns == [("customer_id".into(), "id".into())]));
    let child = source.describe(schema, "children")?;
    assert!(
        child
            .links
            .iter()
            .any(|l| l.table == "parents" && l.columns.len() == 2)
    );
    assert!(!source.describe(schema, "customer_names")?.ddl.is_empty());
    let cols = source.editor_columns(&[(schema.into(), "customers".into())])?;
    assert!(cols[0].iter().any(|(n, _)| n == "payload"));
    let symbols = source.symbols()?;
    assert!(symbols.items.iter().any(|s| s.name == "qa_inc"));
    for category in categories {
        let page = source.objects(schema, *category, 0)?;
        assert!(page.items.len() <= catalog::PAGE_SIZE);
        if matches!(category, catalog::Category::Functions) && !source.pg() {
            assert!(page.items.iter().any(|(n, _)| n.starts_with("qa_inc")));
        }
    }
    use browse::{Browse, Operator, Predicate};
    let cancel = Cancel::default();
    let mut query = Browse {
        filters: vec![
            Predicate::new("city".into(), Operator::Equal, "Even".into()),
            Predicate::new("label".into(), Operator::Contains, "user 1".into()),
        ],
        order: Some(("id".into(), true)),
        ..Default::default()
    };
    let hits = source.page(query.clone().request(&source, &meta, 12)?, &cancel)?;
    assert_eq!(hits.rows[0][0], "1204");
    assert_eq!(hits.rows[11][0], "1182");
    let mut req = hits.request.clone();
    req.offset = 12;
    let more = source.page(req, &cancel)?;
    assert_eq!(more.rows[0][0], "1180");
    let probe = "ж' OR 1=1 -- %_[!";
    query.filters = vec![Predicate::new(
        "label".into(),
        Operator::Contains,
        probe.into(),
    )];
    assert!(
        source
            .page(query.request(&source, &meta, 10)?, &cancel)?
            .rows
            .is_empty()
    );
    let literal = source.dialect().text_literal(probe);
    assert_eq!(
        source.query(&format!("SELECT {literal} AS sample"))?.rows[0][0],
        probe
    );
    let children = source.page(Browse::default().request(&source, &child, 10)?, &cancel)?;
    let link = child.links.iter().find(|l| l.table == "parents").unwrap();
    let related = Browse::related(link, &children, 0).unwrap();
    let parent = source.describe(schema, "parents")?;
    let result = source.page(related.request(&source, &parent, 10)?, &cancel)?;
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0], "2");
    let missing = Browse {
        filters: vec![Predicate::new(
            "label".into(),
            Operator::IsNull,
            String::new(),
        )],
        ..Default::default()
    };
    assert!(
        source
            .page(missing.request(&source, &meta, 10)?, &cancel)?
            .rows
            .is_empty()
    );
    let sql =
        format!("SELECT id,label,city,payload,raw,NULL AS missing FROM {qualified} ORDER BY id");
    let page = source.page(
        Read {
            sql: sql.clone(),
            offset: 200,
            limit: 100,
            browse: Some(Default::default()),
            ..Default::default()
        },
        &Cancel::default(),
    )?;
    assert_eq!(page.rows.len(), 100);
    assert!(page.truncated);
    assert_eq!(page.rows[0][0], "201");
    assert_eq!(page.rows[0][0].kind, Kind::Number);
    assert_eq!(page.rows[0][4].kind, Kind::Binary);
    assert_eq!(page.rows[0][5].kind, Kind::Null);
    let mut next = page.request.clone();
    next.offset = 1200;
    let last = source.page(next, &Cancel::default())?;
    assert_eq!(last.rows.len(), 5);
    assert!(!last.truncated);
    let q = source.page(
        Read {
            sql,
            offset: 200,
            limit: 50,
            ..Default::default()
        },
        &Cancel::default(),
    )?;
    assert_eq!(q.rows.len(), 50);
    assert_eq!(q.rows[0][0], "201");
    assert!(q.truncated && q.request.browse.is_none());
    let mut last_request = q.request;
    last_request.offset = 1200;
    let tail = source.page(last_request, &cancel)?;
    assert_eq!(tail.rows.len(), 5);
    assert!(!tail.truncated);
    assert_eq!(tail.rows[4][0], "1205");
    assert!(source.query("SELECT 1;SELECT 2").is_err());
    assert!(source.query("DELETE FROM customers WHERE 1=0").is_err());
    assert_eq!(source.query("SELECT 1 WHERE 1=0")?.columns.len(), 1);
    Ok(())
}

#[test]
#[ignore = "Requires isolated MariaDB fixture"]
fn maria_driver() -> Result<()> {
    let source = network(Engine::Maria)?;
    let name = source.label();
    run(source, &name, catalog::MARIA)
}
#[test]
#[ignore = "Requires isolated SQL Server fixture"]
fn mssql_driver() -> Result<()> {
    run(network(Engine::Ms)?, "dbo", catalog::MS)
}
#[test]
#[ignore = "Requires isolated MySQL fixture"]
fn mysql_driver() -> Result<()> {
    let source = network(Engine::Mysql)?;
    let name = source.label();
    run(source, &name, catalog::MYSQL)
}
#[test]
#[ignore = "Requires isolated PostgreSQL fixture"]
fn pg_batch_pages_and_full_scan_keep_order_and_types() -> Result<()> {
    let source = postgres()?;
    let cancel = Cancel::default();
    let sql = "SELECT i, repeat('я', CASE WHEN i <= 18 THEN 70000 ELSE 2 END) AS body,
                      NULL::int AS missing, 'ready'::archive.status AS state, date '2026-01-02' AS day
               FROM generate_series(1, 550) AS i ORDER BY i";
    let page = source.page(
        Read {
            offset: 2,
            limit: 32,
            ..Read::from(sql)
        },
        &cancel,
    )?;
    assert_eq!(page.rows.len(), 32);
    assert!(page.truncated);
    assert_eq!(page.rows[0][0], "3");
    assert_eq!(page.rows[31][0], "34");
    assert_eq!(page.temporal(4), Some(Temporal::Date));
    let last = source.page(
        Read {
            offset: 534,
            limit: 16,
            ..page.request.clone()
        },
        &cancel,
    )?;
    assert_eq!(last.rows.len(), 16);
    assert!(!last.truncated);
    assert_eq!(last.rows[15][0], "550");
    let mut all = Grid::default();
    source.scan(&last.request, false, &cancel, &mut all)?;
    assert_eq!(all.rows.len(), 550);
    for (n, row) in all.rows.iter().enumerate() {
        assert_eq!(row[0].kind, Kind::Number);
        assert_eq!(row[0].text, (n + 1).to_string());
        assert_eq!(row[1].text.len(), if n < 18 { 140000 } else { 4 });
        assert_eq!(row[2].kind, Kind::Null);
        assert_eq!(row[3], "ready");
        assert_eq!(row[4], "2026-01-02");
    }
    Ok(())
}

#[test]
#[ignore = "Requires isolated PostgreSQL fixture"]
fn pg_batch_cancellation_stops_within_a_fetch() -> Result<()> {
    struct StopAfterFirst {
        cancel: Cancel,
        seen: usize,
    }
    impl RowSink for StopAfterFirst {
        fn columns(&mut self, _: Vec<String>) -> Result<()> {
            Ok(())
        }
        fn row(&mut self, _: Vec<Cell>) -> Result<()> {
            self.seen += 1;
            self.cancel.request();
            Ok(())
        }
    }

    let source = postgres()?;
    let cancel = Cancel::default();
    let mut sink = StopAfterFirst {
        cancel: cancel.clone(),
        seen: 0,
    };
    let read = Read::from("SELECT generate_series(1, 1000)");
    assert!(source.scan(&read, false, &cancel, &mut sink).is_err());
    assert_eq!(sink.seen, 1);
    Ok(())
}

#[test]
#[ignore = "Requires isolated PostgreSQL fixture"]
fn pg_scopes() -> Result<()> {
    let source = postgres()?;
    run(source.clone(), "public", catalog::PG)?;
    let names = source.catalog()?;
    assert!(names.schemas.contains(&"information_schema".to_string()));
    assert!(names.schemas.contains(&"pg_catalog".to_string()));
    assert!(
        names
            .tables
            .iter()
            .any(|t| t.name == "pg_class" && t.schema == "pg_catalog" && !t.transactional)
    );
    if source.label() != "postgres" {
        assert!(names.siblings.contains(&"postgres".to_string()));
        let other = source.in_database("postgres")?;
        assert_eq!(
            other.query("SELECT current_database()")?.rows[0][0],
            "postgres"
        );
        assert_ne!(source.label(), other.label());
    }
    for (schema, kinds) in [
        (Some("pg_catalog"), catalog::PG),
        (Some("public"), catalog::PG),
        (None, catalog::PG_DATABASE),
        (None, catalog::PG_SERVER),
    ] {
        let counts = source.pg_counts(schema, kinds)?;
        for &kind in kinds {
            let entries = source.objects(schema.unwrap_or_default(), kind, 0)?;
            assert_eq!(
                counts[&kind].min(catalog::PAGE_SIZE),
                entries.items.len(),
                "{schema:?} {kind:?}"
            );
            assert_eq!(entries.more, counts[&kind] > catalog::PAGE_SIZE);
        }
    }
    for (kind, name, fragment) in [
        (catalog::Category::Functions, "qa_inc", "archive.qa_inc"),
        (
            catalog::Category::Types,
            "status",
            "\x27ready\x27\n\x27done\x27",
        ),
    ] {
        let entries = source.objects("archive", kind, 0)?;
        let idx = entries
            .items
            .iter()
            .position(|v| v.0.starts_with(name))
            .unwrap();
        let object = entries.object(idx, "archive", kind).unwrap();
        assert!(object.definition(&source)?.contains(fragment));
    }
    let cancel = Cancel::default();
    let read = |schema: &str| Read {
        sql: "SELECT * FROM orders ORDER BY id".into(),
        schema: Some(schema.to_owned()),
        ..Default::default()
    };
    let a = source.page(read("archive"), &cancel)?;
    assert_eq!(a.rows[0][0], "99001");
    assert_eq!(source.page(read("public"), &cancel)?.rows[0][0], "1");
    assert_eq!(
        source.page(read("Double \" Quote"), &cancel)?.rows[0][0],
        "88001"
    );
    assert!(source.page(read("missing"), &cancel).is_err());
    assert!(source.page(read("empty_ns"), &cancel).is_err());
    assert!(source.page(read("archive, public"), &cancel).is_err());
    assert_eq!(
        source.page("SELECT current_schema()".into(), &cancel)?.rows[0][0],
        "public"
    );
    let mut stale = a.request.clone();
    stale.expected.as_mut().unwrap().path.push("other".into());
    assert!(source.page(stale, &cancel).is_err());
    let mut all = Grid::default();
    source.scan(&a.request, false, &cancel, &mut all)?;
    assert_eq!(all.rows[0][0], "99001");
    let (plan, ns) = pg::plan(&source, &read("archive"), true, &cancel)?;
    assert_eq!(ns.current.as_deref(), Some("archive"));
    assert_eq!(plan[0]["Plan"]["Actual Rows"], 1);
    Ok(())
}

#[test]
#[ignore = "Requires PostgreSQL and MySQL protocol fixtures"]
fn cancel_on_server() -> Result<()> {
    for (src, sql) in [
        (postgres()?, "SELECT pg_sleep(10)"),
        (network(Engine::Maria)?, "SELECT SLEEP(10)"),
        (network(Engine::Mysql)?, "SELECT SLEEP(10)"),
    ] {
        let cancel = Cancel::default();
        let other = cancel.clone();
        let start = Instant::now();
        let job = std::thread::spawn(move || src.page(sql.into(), &other));
        std::thread::sleep(Duration::from_millis(700));
        assert!(!job.is_finished());
        cancel.request();
        assert!(job.join().unwrap().is_err());
        assert!(start.elapsed() < Duration::from_secs(6));
    }
    Ok(())
}

#[test]
#[ignore = "Requires SQL Server fixture"]
fn mssql_cancel_and_types() -> Result<()> {
    let source = network(Engine::Ms)?;
    let Source::Server(profile) = &source else {
        unreachable!()
    };
    server::cancel_wait(profile)?;
    assert_eq!(source.query("SELECT dbo.qa_inc(42) AS v")?.rows[0][0], "43");
    let g=source.query("SELECT CAST(1 AS bit) AS ok,CAST('2026-03-29' AS date) AS d, CAST(4.50 AS decimal(12,2)) AS total,CAST(N'<a>test</a>' AS xml) AS example")?;
    assert_eq!(g.rows[0][0].kind, Kind::Bool);
    assert_eq!(g.rows[0][1], "2026-03-29");
    assert_eq!(g.rows[0][2], "4.50");
    assert_eq!(g.rows[0][3], "<a>test</a>");
    assert!(
        source
            .routine_definition("dbo", "qa_inc")?
            .contains("RETURNS")
    );
    Ok(())
}

#[test]
#[ignore = "Requires all SQL fixtures"]
fn enforce_tls_and_query_permissions() -> Result<()> {
    let mut list = vec![postgres()?];
    for engine in [Engine::Ms, Engine::Maria, Engine::Mysql] {
        let source = network(engine)?;
        let Source::Server(p) = &source else {
            unreachable!()
        };
        p.check()?;
        let mut strict = p.options.clone();
        strict.tls = server::Tls::VerifyFull;
        let strict = strict.prepare(engine, "dbhero", &std::env::var("DBHERO_PASSWORD")?)?;
        // These isolated servers use self-signed certificates.
        assert!(strict.query("SELECT 1").is_err());
        list.push(source);
    }
    for source in list {
        for sql in [
            "DELETE FROM customers WHERE 1=0",
            "SELECT 1; SELECT 2",
            "UPDATE customers SET label=label WHERE 1=0",
        ] {
            assert!(source.query(sql).is_err());
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires isolated PostgreSQL fixture"]
fn pg_monitoring() -> Result<()> {
    let source = postgres()?;
    let access = source.catalog()?.monitoring;
    use stats::Report::*;
    for r in [
        Sessions, Database, Active, Long, Idle, Waiting, Blockers, Tables, Indexes, Sizes, Vacuum,
        Io,
    ] {
        assert!(access.has(r), "missing {r:?}: {access:?}");
    }
    let mut observer = pg::connect(&source)?;
    let mut transaction = observer.build_transaction().read_only(true).start()?;
    let pid: i32 = transaction
        .query_one("SELECT pg_backend_pid()", &[])?
        .try_get(0)?;
    let summary = access.sample(&source, 0)?;
    assert!(summary.totals.is_some());
    let activity = summary.activity.unwrap();
    assert!(activity.long >= 1 && activity.idle >= 1);
    let focus = source.query(&access.sql(Sessions, 0, Some(pid)).unwrap())?;
    assert_eq!(focus.rows.len(), 1);
    assert_eq!(focus.rows[0][0].text, pid.to_string());
    transaction.rollback()?;
    for report in stats::REPORTS {
        if let Some(sql) = access.sql(*report, 60, None) {
            let grid = source
                .query(&sql)
                .with_context(|| format!("monitor {report:?}"))?;
            assert!(!grid.columns.is_empty());
        }
    }
    Ok(())
}
