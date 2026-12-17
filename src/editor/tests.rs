use super::*;

#[test]
fn cursor_picks_one_statement_across_quotes_and_comments() {
    let sql = "SELECT 'один;два';\n-- ;\nSELECT $tag$;три$tag$ /* ; */;\nSELECT 4;  ";
    assert_eq!(
        statement(sql, sql.find("два").unwrap(), Dialect::Pg),
        "SELECT 'один;два';"
    );
    assert_eq!(
        statement(sql, sql.find("три").unwrap(), Dialect::Pg),
        "SELECT $tag$;три$tag$ /* ; */;"
    );
    assert_eq!(statement(sql, sql.len(), Dialect::Pg), "SELECT 4;");
    assert_eq!(
        statement("SELECT 1; SELECT 2;", 9, Dialect::Sqlite),
        "SELECT 1;"
    );
    assert_eq!(
        statement("SELECT 1; SELECT [x;y];", 20, Dialect::Sqlite),
        "SELECT [x;y];"
    );
}

fn index(source: Source) -> Arc<Index> {
    let db::Catalog { schemas, tables } = source.catalog().unwrap();
    let state = catalog::State::new(schemas, &tables, source.pg());
    Index::new(&source, &tables, &state)
}
fn items(index: &Index, d: Dialect, sql: &str) -> Vec<Choice> {
    let offset = sql.find('|').unwrap_or(sql.len());
    let sql = sql.replace('|', "");
    Query::parse(&sql, offset, d, false)
        .map(|q| index.suggest(&q, d))
        .unwrap_or_default()
}
fn names(index: &Index, d: Dialect, sql: &str) -> Vec<String> {
    items(index, d, sql).into_iter().map(|c| c.name).collect()
}
#[test]
fn clause_order() {
    let i = index(Source::Demo);
    for (sql, expected) in [
        ("sel", "SELECT"),
        ("SELECT * FR", "FROM"),
        ("SELECT * FROM customers GR", "GROUP BY"),
        ("SELECT city FROM customers GROUP ", "BY"),
        ("SELECT city FROM customers GROUP BY city HA", "HAVING"),
        (
            "SELECT city FROM customers GROUP BY city HAVING COUNT(*) > 2 ORDE",
            "ORDER BY",
        ),
        ("SELECT city FROM customers ORDER BY city DE", "DESC"),
        ("SELECT c.id FROM customers c LEFT ", "JOIN"),
        ("SELECT * FROM customers c JOIN orders o ", "ON"),
        ("SELECT 1 UNION ALL SEL", "SELECT"),
        (
            "SELECT city FROM customers GROUP BY city HAVING COU",
            "COUNT",
        ),
        ("SELECT 1; sel", "SELECT"),
        (
            "SELECT * FROM customers WHERE id IN (SELECT id FROM orders GRO",
            "GROUP BY",
        ),
    ] {
        assert!(
            names(&i, Sqlite, sql).contains(&expected.to_owned()),
            "{sql}"
        );
    }
    assert!(names(&i, Sqlite, "SELECT city FROM customers ORDER BY city GR").is_empty());
    assert!(names(&i, Sqlite, "SELECT * FROM customers WHERE city = 1 HA").is_empty());
}
#[test]
fn sqlite_catalog_and_aliases() {
    let i = index(Source::Demo);
    for (sql, expected) in [
        ("SELECT * FROM ma", "main"),
        ("SELECT * FROM main.cu", "customers"),
        ("SELECT c.em| FROM main.customers AS c", "email"),
        (
            "SELECT sub.to| FROM (SELECT city AS town FROM customers) AS sub",
            "town",
        ),
        ("SELECT * FROM customers AS c WHERE c.na", "name"),
        (
            "SELECT * FROM customers AS c WHERE EXISTS (SELECT o.i| FROM orders o)",
            "id",
        ),
        ("SELECT city AS town FROM customers ORDER BY to", "town"),
        (
            "WITH x AS (SELECT city AS place FROM customers) SELECT x.pl| FROM x",
            "place",
        ),
        ("SELECT json_va", "json_valid"),
        ("SELECT CAST(1 AS TE", "TEXT"),
    ] {
        assert!(
            names(&i, Sqlite, sql).contains(&expected.to_owned()),
            "{sql}"
        );
    }
    assert_eq!(i.cache.lock().unwrap().columns.len(), 2);
    assert_eq!(
        items(
            &i,
            Sqlite,
            "SELECT i| FROM customers c JOIN orders o ON c.id=o.id"
        )
        .into_iter()
        .filter(|x| x.kind == K::FIELD)
        .map(|x| x.insert)
        .collect::<Vec<_>>(),
        ["c.id", "o.id"]
    );
}
#[test]
fn dialects_are_isolated() {
    let i = index(Source::Demo);
    for (d, sql, want) in [
        (Ms, "SELECT TO", "TOP"),
        (Ms, "SELECT GETD", "GETDATE"),
        (Mysql, "SELECT DATE_F", "DATE_FORMAT"),
        (Maria, "SELECT JSON_DE", "JSON_DETAILED"),
        (Pg, "SELECT city::js", "jsonb"),
        (Mongo, "db.orders.fi", "find"),
        (Mongo, "db.orders.aggregate([{ $ma", "$match"),
        (Mongo, "db.orders.find().li", "limit"),
    ] {
        assert!(names(&i, d, sql).contains(&want.to_owned()), "{sql}");
    }
    assert!(names(&i, Ms, "SELECT * FROM cu").is_empty());
    assert!(!names(&i, Ms, "SELECT * FROM users ").contains(&"LIMIT".into()));
    assert!(i.cache.lock().unwrap().symbols.is_none());
}
#[test]
fn literals_identifiers_and_unicode() {
    for text in [
        "SELECT 'пароль",
        "SELECT $body$ x",
        "-- SELECT ",
        "SELECT /* comment /* nested */ u",
        "SELECT 'x''y",
    ] {
        assert!(Query::parse(text, text.len(), Pg, false).is_none());
    }
    let sql = "SELECT 'я😀', c.\"Поле\" FROM customers c";
    let q = Query::parse(sql, sql.find("ле").unwrap(), Pg, false).unwrap();
    assert_eq!(&sql[q.range], "\"Поле\"");
    assert_eq!(q.prefix, "По");
    assert_eq!(Pg.ident("Order\"Test", false), "\"Order\"\"Test\"");
    assert_eq!(Mysql.ident("x`a", false), "`x``a`");
    assert_eq!(Ms.ident("a]b", false), "[a]]b]");
}
#[test]
fn postgres_routines_in_drafts() {
    let i = index(Source::Demo);
    check_sizes(&i);
    assert!(items(&i, Sqlite, "SELECT pg_tablesize").is_empty());
    assert!(items(&i, Pg, "SELECT * FROM customers WHERE name='pg_tablesize").is_empty());
    assert!(
        items(&i, Pg, "SELECT dateTrun")
            .iter()
            .any(|c| c.name == "date_trunc")
    );
}

fn check_sizes(i: &Index) {
    for sql in [
        "SELECT pg_tablesize",
        "select PG_TABLESIZ",
        "pg_tablesize",
        "SELECT pgtablesize",
        "SELECT pg_catalog.pg_tablesize",
        "SELECT pg_size_pretty(pg_tablesiz",
        "SELECT * FROM pg_tablesize",
        "SELECT * FROM customers WHERE pg_tablesize",
    ] {
        let results = items(i, Pg, sql);
        assert_eq!(
            results.first().map(|c| c.insert.as_str()),
            Some("pg_table_size("),
            "{sql}"
        );
    }
    assert_eq!(
        items(i, Pg, "SELECT pg_tablesize|('customers')")[0].insert,
        "pg_table_size"
    );
    assert_eq!(
        items(i, Pg, "SELECT pg_totalrelationsize")[0].insert,
        "pg_total_relation_size("
    );
    assert!(
        names(i, Pg, "SELECT pg_")
            .iter()
            .take(15)
            .any(|s| s == "pg_table_size")
    );
}

#[test]
fn pg_routines_respect_visibility_and_quoted_names() {
    let source = db::pg::Options {
        user: "test".into(),
        mode: db::pg::Mode::Disable,
        ..Default::default()
    }
    .prepare()
    .unwrap();
    let catalog = catalog::State::new(vec!["public".into(), "archive".into()], &[], true);
    let i = Index::new(&source, &[], &catalog);
    let mut symbols = Symbols::default();
    for (schema, name, visible) in [
        ("archive", "report_size", false),
        ("public", "report_size", true),
        ("public", "reportsize", true),
    ] {
        symbols.items.push(db::symbols::Symbol {
            schema: schema.into(),
            name: name.into(),
            kind: Kind::Function,
            signature: "integer".into(),
            result: "bigint".into(),
            visible,
        });
    }
    i.cache.lock().unwrap().symbols = Some(symbols);
    let choices = items(&i, Pg, "SELECT reportsize");
    assert_eq!(
        choices
            .iter()
            .map(|c| c.insert.as_str())
            .collect::<Vec<_>>(),
        ["reportsize(", "report_size(", "archive.report_size("]
    );
    assert_eq!(
        items(&i, Pg, "SELECT archive.reportsize")[0].insert,
        "report_size("
    );
    assert_eq!(items(&i, Pg, "SELECT \"reportsize").len(), 1);
}

#[test]
#[ignore = "Requires db-hero-lab"]
fn postgres_lab_editor() {
    let profile = crate::profiles::list()
        .unwrap()
        .into_iter()
        .find(|p| p.name == "Стенд DB Hero")
        .unwrap();
    verify_pg(&index(
        profile.prepare(&profile.read_secrets().unwrap()).unwrap(),
    ));
}

#[test]
#[ignore = "Requires the local editor test fixture"]
fn postgres_local_editor() {
    let source = db::pg::Options {
        host: "127.0.0.1".into(),
        port: std::env::var("DBHERO_TEST_PG_PORT")
            .unwrap()
            .parse()
            .unwrap(),
        user: "dbhero".into(),
        password: std::env::var("DBHERO_TEST_PG_PASSWORD").unwrap(),
        mode: db::pg::Mode::Disable,
        ..Default::default()
    }
    .prepare()
    .unwrap();
    let i = index(source);
    verify_pg(&i);
    assert!(names(&i, Pg, "SELECT 1::order_s").contains(&"order_state".into()));
    assert!(names(&i, Pg, "CALL public.hero_").contains(&"hero_proc".into()));
    assert!(items(&i, Pg, "SELECT hero_te")[0].docs[0].contains("integer"));
}
fn verify_pg(i: &Index) {
    check_sizes(i);
    let call = items(i, Pg, "SELECT pg_tablesize").remove(0);
    assert!(
        call.docs
            .iter()
            .any(|s| s.contains("regclass") && s.contains("bigint"))
    );
    assert_eq!(
        i.source
            .query(&format!(
                "SELECT {}'public.customers'::regclass)",
                call.insert
            ))
            .unwrap()
            .rows
            .len(),
        1
    );
    assert_eq!(
        items(i, Pg, "SELECT pg_getfunctionidentityargu")[0].insert,
        "pg_get_function_identity_arguments("
    );
    assert_eq!(
        items(i, Pg, "SELECT * FROM cust")[0].insert,
        "public.customers"
    );
    assert_eq!(
        items(i, Pg, "SELECT * FROM public.cust")[0].insert,
        "customers"
    );
    assert!(names(i, Pg, "SELECT c.i| FROM public.customers c").contains(&"id".into()));
    assert!(names(i, Pg, "SELECT pg_catalog.pg_typeo").contains(&"pg_typeof".into()));
    assert!(names(i, Pg, "SELECT 'a'::pg_catalog.var").contains(&"varchar".into()));
    assert!(
        i.cache
            .lock()
            .unwrap()
            .symbols
            .as_ref()
            .unwrap()
            .items
            .len()
            > 1000
    );
}
