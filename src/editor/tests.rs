use super::*;

fn script(sql: &str, dialect: Dialect) -> Vec<&str> {
    context::batches(sql, dialect)
        .into_iter()
        .map(|r| &sql[r])
        .collect()
}

#[test]
fn sql_server_respects_batches_and_separates_showplan_commands() {
    let sql = "SET SHOWPLAN_ALL ON;\r\nSELECT * FROM dbo.SomeView;\r\nSET SHOWPLAN_ALL OFF;";
    assert_eq!(
        script(sql, Ms),
        [
            "SET SHOWPLAN_ALL ON;",
            "SELECT * FROM dbo.SomeView;",
            "SET SHOWPLAN_ALL OFF;"
        ]
    );
    assert_eq!(
        statement(sql, sql.find("SomeView").unwrap(), Ms),
        "SELECT * FROM dbo.SomeView;"
    );
    let sql = "set showplan_xml on\nselect N'GO; SET SHOWPLAN_TEXT OFF'\nset showplan_xml off";
    assert_eq!(
        script(sql, Ms),
        [
            "set showplan_xml on",
            "select N'GO; SET SHOWPLAN_TEXT OFF'",
            "set showplan_xml off"
        ]
    );
    let sql = "DECLARE @v int = 1; SELECT @v;\nGO -- next\nSELECT [go];\nGo\n";
    assert_eq!(
        script(sql, Ms),
        ["DECLARE @v int = 1; SELECT @v;", "SELECT [go];"]
    );
    let sql = "CREATE OR ALTER PROCEDURE dbo.p AS BEGIN SELECT 1; SELECT 2; END;\nGO\nEXEC dbo.p;";
    assert_eq!(script(sql, Ms).len(), 2);
    assert_eq!(
        statement(sql, sql.find("SELECT 2").unwrap(), Ms),
        &sql[..sql.find('\n').unwrap()]
    );
}

#[test]
fn compound_bodies_stay_together_in_scripts() {
    let trigger = "CREATE TRIGGER t AFTER INSERT ON a BEGIN INSERT INTO b VALUES (CASE WHEN new.i=0 THEN 1 ELSE 2 END); UPDATE c SET i=1; END;";
    assert_eq!(
        script(&format!("{trigger} SELECT 3;"), Sqlite),
        [trigger, "SELECT 3;"]
    );
    let body = "CREATE PROCEDURE p() BEGIN IF 1 THEN SELECT 1; END IF; SELECT 2; END;";
    for dialect in [Mysql, Maria] {
        assert_eq!(
            script(&format!("{body} CALL p();"), dialect),
            [body, "CALL p();"]
        );
    }
    assert_eq!(
        script("DO $$ BEGIN PERFORM 1; END $$; SELECT 1;", Pg).len(),
        2
    );
}

#[test]
fn executable_comments_and_compound_postgres_sql_reach_the_engine_intact() {
    let body = "CREATE FUNCTION f(x int) RETURNS int LANGUAGE SQL BEGIN ATOMIC SELECT CASE WHEN x=0 THEN 1 ELSE x END; SELECT x+1; END;";
    assert_eq!(
        script(&format!("{body} SELECT 5;"), Pg),
        [body, "SELECT 5;"]
    );
    assert_eq!(statement(body, body.find("x+1").unwrap(), Pg), body);
    let rule = "CREATE RULE r AS ON INSERT TO t DO ALSO (NOTIFY x; NOTIFY y;);";
    assert_eq!(script(rule, Pg), [rule]);
    for dialect in [Mysql, Maria] {
        assert_eq!(
            script(
                "/*!40101 SET @x=1 */; SELECT 1--2; -- c\nSELECT 3;",
                dialect
            ),
            ["/*!40101 SET @x=1 */;", "SELECT 1--2;", "SELECT 3;"]
        );
    }
    assert_eq!(script("/*M! SET @a=1 */;", Maria), ["/*M! SET @a=1 */;"]);
    assert_eq!(script("SELECT 1 /*", Pg), ["SELECT 1 /*"]);
    assert!(script("/* ordinary comment */ -- nothing", Pg).is_empty());
}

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
    let db::Catalog {
        schemas,
        tables,
        namespace,
        ..
    } = source.catalog().unwrap();
    let mut state = catalog::State::new(schemas, &tables, source.pg());
    state.namespace = namespace;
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
    let i = index(Source::demo());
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
    let i = index(Source::demo());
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
fn redis_command_completion_keeps_keys_intact() {
    let i = index(Source::demo());
    assert_eq!(names(&i, Redis, "PING\nhge"), ["HGET", "HGETALL"]);
    assert_eq!(names(&i, Redis, "JSON.S"), ["JSON.SET"]);
    assert!(names(&i, Redis, "SET user:42 hge").is_empty());
    assert!(names(&i, Redis, "# set").is_empty());
    let text = "GET cart:23.item";
    let q = Query::parse(text, 11, Redis, false).unwrap();
    assert_eq!(q.prefix, "cart:23");
    assert_eq!(&text[q.range], "cart:23.item");
    assert!(draft::placeholders("SET :name id:tok", Redis).is_empty());
    let text = "SET k 'a;b'\r\n# comment\n  GET k;PING";
    assert_eq!(script(text, Redis), ["SET k 'a;b'", "GET k", "PING"]);
    assert_eq!(statement(text, text.find("comment").unwrap(), Redis), "");
    assert_eq!(statement(text, text.find("  GET").unwrap(), Redis), "GET k");
    assert_eq!(statement(text, text.len(), Redis), "PING");
}

#[test]
fn mongodb_suggests_collections_fields_and_supported_methods() {
    let mut i = index(Source::demo());
    let state = Arc::get_mut(&mut i).unwrap();
    state.native = Mongo;
    state
        .tables
        .push((("main".into(), "shop.data".into()), "Collections"));
    assert_eq!(names(&i, Mongo, "db.cust"), ["customers"]);
    assert_eq!(
        items(&i, Mongo, "db.shop")[0].insert,
        "getCollection(\"shop.data\")"
    );
    assert_eq!(names(&i, Mongo, "db.customers.find({ema"), ["email"]);
    assert_eq!(
        names(&i, Mongo, "db.getCollection(\"customers\").find({ema"),
        ["email"]
    );
    assert!(names(&i, Mongo, "db.customers.find().forE").is_empty());
    assert_eq!(
        names(&i, Mongo, "db.getCollection('shop.data').ins"),
        ["insertOne", "insertMany"]
    );
    assert_eq!(names(&i, Mongo, "session.start"), ["startTransaction"]);
    assert!(draft::placeholders("db.t.find({active:true,x:null})", Mongo).is_empty());
    assert_eq!(
        script("db.t.find({note:'a;b'}); //more\n db.t.find();", Mongo).len(),
        2
    );
}

#[test]
fn cql_use_suggests_only_matching_keyspaces() {
    let mut i = index(Source::demo());
    let state = Arc::get_mut(&mut i).unwrap();
    state.native = Cassandra;
    state.schemas = vec!["system".into(), "ShopLogs".into()];
    let values = items(&i, Cassandra, "USE sho");
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].insert, "\"ShopLogs\"");
    assert_eq!(names(&i, Cassandra, "DESCRIBE KEYSPACE sy"), ["system"]);
    let text = "SELECT * FROM cust";
    let q = Query::parse(text, text.len(), Cassandra, false).unwrap();
    let items = i.suggest_in(&q, Cassandra, Some("ShopLogs"));
    let choice = items.iter().find(|c| c.name == "customers").unwrap();
    assert_eq!(choice.insert, "main.customers");
}

#[test]
fn dialects_are_isolated() {
    let i = index(Source::demo());
    for (d, sql, want) in [
        (Ms, "SELECT TO", "TOP"),
        (Ms, "SELECT GETD", "GETDATE"),
        (Mysql, "SELECT DATE_F", "DATE_FORMAT"),
        (Maria, "SELECT JSON_DE", "JSON_DETAILED"),
        (ClickHouse, "SELECT toStartOfH", "toStartOfHour"),
        (ClickHouse, "SELECT * FROM events PREW", "PREWHERE"),
        (
            ClickHouse,
            "SELECT * FROM events PREWHERE id > 0 WH",
            "WHERE",
        ),
        (ClickHouse, "SELECT * FROM events LIMIT 100 FORM", "FORMAT"),
        (Cassandra, "SELECT writet", "writetime"),
        (Cassandra, "SELECT * FROM events PER P", "PARTITION LIMIT"),
        (
            Cassandra,
            "SELECT * FROM events WHERE id=1 ALL",
            "ALLOW FILTERING",
        ),
        (Cassandra, "UPDATE events USING T", "TTL"),
        (
            ClickHouse,
            "SELECT * FROM events FORMAT JSONE",
            "JSONEachRow",
        ),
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
    let i = index(Source::demo());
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
            description: String::new(),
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

pub(crate) fn verify_scopes(source: Source) {
    let i = index(source);
    let in_scope = |sql: &str, scope: &str| {
        let offset = sql.find('|').unwrap_or(sql.len());
        let q = Query::parse(&sql.replace('|', ""), offset, Pg, false).unwrap();
        i.suggest_in(&q, Pg, Some(scope))
    };
    for scope in ["public", "archive", "public"] {
        let c = in_scope("SELECT o.| FROM orders o", scope);
        assert_eq!(c.iter().any(|c| c.name == "note"), scope == "archive");
        assert_eq!(c.iter().any(|c| c.name == "amount"), scope == "public");
        let call = "SELECT qa_inc(";
        let q = Query::parse(call, call.len(), Pg, false).unwrap();
        let hint = i.signature(&q, Some(scope));
        assert_eq!(hint.is_some(), scope == "archive");
        if let Some(hint) = hint {
            assert!(hint.label().contains("integer"));
        }
        let overloaded = "SELECT pg_catalog.date_trunc('week', ";
        let q = Query::parse(overloaded, overloaded.len(), Pg, false).unwrap();
        let mut hint = i.signature(&q, Some(scope)).unwrap();
        assert!(hint.count() >= 2);
        let current = hint.label().to_owned();
        hint.cycle();
        assert_ne!(hint.label(), current);
        let routine = in_scope("SELECT qa_inc", scope);
        assert_eq!(
            routine[0].insert,
            if scope == "public" {
                "archive.qa_inc("
            } else {
                "qa_inc("
            }
        );
        let t = in_scope("SELECT * FROM ord", scope);
        assert_eq!(t[0].insert, format!("{scope}.orders"));
    }
}

#[test]
fn unavailable_routine_metadata_never_leaks_columns_across_schemas() {
    let source = Source::demo();
    let mut catalog = source.catalog().unwrap();
    let mut state =
        catalog::State::new(vec!["main".into(), "archive".into()], &catalog.tables, true);
    state.namespace = catalog.namespace;
    let binding = context::Binding {
        table: "customers".into(),
        ..Default::default()
    };
    let selected = Cache {
        scope: Some("archive".into()),
        ..Default::default()
    };
    let index = Index::new(&source, &catalog.tables, &state);
    assert_eq!(
        index.resolve(&binding, &Cache::default()).unwrap().0,
        "main"
    );
    assert!(index.resolve(&binding, &selected).is_none());
    catalog
        .tables
        .iter_mut()
        .for_each(|t| t.schema = "archive".into());
    let index = Index::new(&source, &catalog.tables, &state);
    assert_eq!(index.resolve(&binding, &selected).unwrap().0, "archive");
    assert!(index.resolve(&binding, &Cache::default()).is_none());
}

#[test]
fn sqlite_call_keeps_the_selected_overload_as_the_cursor_moves() {
    let i = index(Source::demo());
    let hint = |sql: &str| {
        i.signature(&Query::parse(sql, sql.len(), Sqlite, false).unwrap(), None)
            .unwrap()
    };
    let mut first = hint("SELECT substr(");
    assert_eq!(first.count(), 2);
    first.cycle();
    assert_eq!(first.label(), "substr(text, start, length)");
    let mut second = hint("SELECT substr(name, ");
    second.carry_selection(&first);
    assert_eq!(second.number(), 2);
    let (label, range) = second.display(72);
    assert_eq!(&label[range], "start");
    let mut third = hint("SELECT substr(name, 2, ");
    third.carry_selection(&second);
    assert_eq!(third.count(), 1);
    let (label, range) = third.display(72);
    assert_eq!(&label[range], "length");
}
