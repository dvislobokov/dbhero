//! These tests only modify session-local state.
use super::{Engine, network, postgres};
use crate::db::{
    Cancel, Kind, Read, Source,
    console::{Plan, Session},
};
use anyhow::Result;

fn scalar(session: &Session, source: &Source, sql: &str) -> Result<String> {
    let result = session.execute(source, &sql.into(), &Cancel::default())?;
    Ok(result[0].rows[0][0].text.clone())
}

#[test]
#[ignore = "Requires SQL Server"]
fn mssql_console() -> Result<()> {
    let source = network(Engine::Ms)?;
    let session = Session::default();
    let run = |sql: &str| session.execute(&source, &sql.into(), &Cancel::default());
    let first = scalar(&session, &source, "SELECT @@SPID")?;
    run("CREATE TABLE #qa(id int PRIMARY KEY)")?;
    assert_eq!(run("INSERT INTO #qa VALUES (6)")?[0].rows[0][0], "1");
    assert_eq!(scalar(&session, &source, "SELECT @@ROWCOUNT")?, "1");
    run("BEGIN TRAN")?;
    assert!(session.status().unwrap().transaction);
    run("BEGIN TRAN; COMMIT TRAN;")?;
    assert!(session.status().unwrap().transaction);
    run("UPDATE #qa SET id=8")?;
    assert_eq!(scalar(&session, &source, "SELECT id FROM #qa")?, "8");
    run("ROLLBACK")?;
    assert!(!session.status().unwrap().transaction);
    assert_eq!(scalar(&session, &source, "SELECT id FROM #qa")?, "6");
    assert!(
        Session::default()
            .execute(&source, &"SELECT id FROM #qa".into(), &Cancel::default())
            .is_err()
    );
    let xml = scalar(
        &session,
        &source,
        "select v.xdata\nfrom (\n  select o.*\n  from sys.objects o\n  for xml raw, root, type\n)v(xdata)",
    )?;
    assert!(xml.contains("<root>") && xml.contains("<row "));
    assert_eq!(
        run("DECLARE @i int=7; SELECT @i; SELECT @i+1;")?[1].rows[0][0],
        "8"
    );
    assert_eq!(run("EXEC sp_executesql N'SELECT 42'")?[0].rows[0][0], "42");
    run("SET SHOWPLAN_ALL ON;")?;
    let plan = run("SELECT * FROM #qa;")?;
    assert!(plan[0].columns.iter().any(|name| name == "PhysicalOp"));
    run("SET SHOWPLAN_ALL OFF;")?;
    assert_eq!(scalar(&session, &source, "SELECT @@SPID")?, first);
    let script =
        "SET SHOWPLAN_ALL ON; SELECT * FROM #no_such_table; SET SHOWPLAN_ALL OFF; DELETE FROM #qa;";
    let statements = crate::editor::context::batches(script, crate::editor::Dialect::Ms)
        .into_iter()
        .map(|range| crate::editor::Statement::plain(script[range].into()))
        .collect();
    let (_, problem) = crate::run::execute_batch(
        &source,
        Some(&session),
        statements,
        &Cancel::default(),
        None,
    );
    assert!(problem.is_some());
    assert!(session.status().unwrap().showplan.is_none());
    assert_eq!(scalar(&session, &source, "SELECT id FROM #qa")?, "6");
    assert_eq!(scalar(&session, &source, "SELECT @@SPID")?, first);
    for (analyze, sql) in [(false, "DELETE FROM #qa"), (true, "SELECT * FROM #qa")] {
        let (Plan::SqlServer(xml), _) =
            session.plan(&source, &sql.into(), analyze, &Cancel::default())?
        else {
            unreachable!()
        };
        assert!(xml[0].contains("<RelOp"));
        assert_eq!(xml[0].contains("RunTimeCountersPerThread"), analyze);
        assert_eq!(scalar(&session, &source, "SELECT id FROM #qa")?, "6");
    }
    assert!(
        session
            .plan(
                &source,
                &"SELECT * FROM #no_such_table".into(),
                false,
                &Cancel::default()
            )
            .is_err()
    );
    assert_eq!(scalar(&session, &source, "SELECT @@SPID")?, first);
    run("DELETE FROM #qa")?;
    run("DROP TABLE #qa")?;
    Ok(())
}

#[test]
#[ignore = "Requires SQL Server fixture"]
fn mssql_console_procedure_pages() -> Result<()> {
    let source = network(Engine::Ms)?;
    let session = Session::default();
    let run = |sql: &str| session.execute(&source, &sql.into(), &Cancel::default());
    let g = run("EXEC dbo.qa_list;")?.remove(0);
    assert_eq!(g.rows.len(), g.request.limit);
    assert!(g.truncated);
    let mut next = g.request;
    next.offset = 1200;
    assert_eq!(source.page(next, &Cancel::default())?.rows.len(), 5);
    run("SET SHOWPLAN_ALL ON;")?;
    let plan = run("SELECT * FROM dbo.customer_names;")?;
    assert!(plan[0].columns.iter().any(|name| name == "PhysicalOp"));
    run("SET SHOWPLAN_ALL OFF;")?;
    Ok(())
}

#[test]
#[ignore = "Requires SQL Server fixture"]
fn mssql_cancel_preserves_acknowledged_connection() -> Result<()> {
    let source = network(Engine::Ms)?;
    let session = Session::default();
    let first = scalar(&session, &source, "SELECT @@SPID")?;
    session.execute(
        &source,
        &"CREATE TABLE #before_cancel(i int); INSERT INTO #before_cancel VALUES (42);".into(),
        &Cancel::default(),
    )?;
    let cancel = Cancel::default();
    let signal = cancel.clone();
    let stop = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        signal.request();
    });
    let start = std::time::Instant::now();
    let err = session
        .execute(
            &source,
            &"WAITFOR DELAY '00:00:15'; SELECT 1;".into(),
            &cancel,
        )
        .unwrap_err();
    stop.join().unwrap();
    assert!(start.elapsed().as_secs() < 12, "{err:#}");
    assert!(session.status().is_some(), "{err:#}");
    assert_eq!(scalar(&session, &source, "SELECT @@SPID")?, first);
    assert_eq!(
        scalar(&session, &source, "SELECT i FROM #before_cancel")?,
        "42"
    );
    Ok(())
}

#[test]
#[ignore = "Requires SQL Server login with a default database"]
fn mssql_default_database() -> Result<()> {
    let Source::Server(profile) = network(Engine::Ms)? else {
        unreachable!()
    };
    let mut options = profile.options.clone();
    options.database.clear();
    let source = options.prepare(Engine::Ms, "dbhero", &std::env::var("DBHERO_PASSWORD")?)?;
    assert!(!source.label().is_empty());
    assert_eq!(
        source.label(),
        scalar(&Session::default(), &source, "SELECT DB_NAME()")?
    );
    Ok(())
}

#[test]
#[ignore = "Requires SQL Server fixture"]
fn mssql_scripts() -> Result<()> {
    let source = network(Engine::Ms)?;
    let customers = source.describe("dbo", "customers")?;
    assert!(
        customers.ddl.contains("CREATE TABLE [dbo].[customers]"),
        "{}",
        customers.ddl
    );
    assert!(customers.ddl.contains("PRIMARY KEY CLUSTERED ([id])"));
    assert!(customers.ddl.contains("DEFAULT"));
    assert!(
        customers
            .ddl
            .contains("CREATE NONCLUSTERED INDEX [idx_customers_label]")
    );
    assert!(!customers.ddl.contains("REFERENCES"));
    let child = source.describe("dbo", "children")?;
    assert!(
        child
            .ddl
            .contains("FOREIGN KEY ([x], [y]) REFERENCES [dbo].[parents] ([x], [y])"),
        "{}",
        child.ddl
    );
    assert!(
        source
            .describe("dbo", "customer_names")?
            .ddl
            .contains("CREATE VIEW")
    );
    let edits = source.describe("dbo", "qa_edits")?;
    assert!(edits.ddl.contains("PERSISTED"));
    let Source::Server(profile) = &source else {
        unreachable!()
    };
    use crate::db::catalog::Category::*;
    assert!(
        profile
            .ms_object_script("dbo", "qa_counter", Sequences)?
            .contains("CREATE SEQUENCE")
    );
    assert!(
        profile
            .ms_object_script("dbo", "qa_list", Procedures)?
            .contains("CREATE PROCEDURE")
    );
    assert!(
        profile
            .ms_object_script("dbo", "qa_inc", Functions)?
            .contains("CREATE FUNCTION")
    );
    if std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
        && source.label() == "dbhero_test"
    {
        let session = Session::default();
        let run = |sql: &str| session.execute(&source, &sql.into(), &Cancel::default());
        run("BEGIN TRAN")?;
        for (i, t) in [customers, edits].iter().enumerate() {
            let name = format!("[workbench].[qa_copy_{i}]");
            let sql = t.ddl.replace(&format!("[dbo].[{}]", t.name), &name);
            run(&sql)?;
            run(&format!("SELECT TOP(0) * FROM {name}"))?;
        }
        run("ROLLBACK")?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires PostgreSQL"]
fn postgres_console() -> Result<()> {
    let source = postgres()?;
    let s = Session::default();
    let run = |sql: &str| s.execute(&source, &sql.into(), &Cancel::default());
    let id = scalar(&s, &source, "SELECT pg_backend_pid()")?;
    // The test login may default to read-only. Only this test's
    // transactions request writes, and only to a temporary table.
    run("BEGIN READ WRITE")?;
    run("CREATE TEMP TABLE qa_session (id int)")?;
    run("INSERT INTO qa_session VALUES (10)")?;
    run("COMMIT")?;
    let copy = run("COPY (SELECT id FROM qa_session) TO STDOUT WITH (FORMAT CSV, HEADER)")?;
    assert_eq!(copy[0].rows[0][0], "id");
    assert_eq!(copy[0].rows[1][0], "10");
    let binary = run("COPY (SELECT 1) TO STDOUT WITH (FORMAT BINARY)")?;
    assert_eq!(binary[0].rows[0][0].kind, Kind::Binary);
    run("BEGIN READ WRITE")?;
    let rejected = run("COPY qa_session FROM STDIN").unwrap_err();
    assert!(
        rejected
            .downcast_ref::<::postgres::Error>()
            .unwrap()
            .as_db_error()
            .is_some()
    );
    assert!(s.status().unwrap().transaction);
    run("/* recover */ ROLLBACK;")?;
    assert!(!s.status().unwrap().transaction);
    assert_eq!(scalar(&s, &source, "SELECT pg_backend_pid()")?, id);
    run("BEGIN")?;
    run("SET LOCAL application_name='dbhero_qa'")?;
    run("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")?;
    run("ROLLBACK")?;
    run("BEGIN READ WRITE")?;
    run("UPDATE qa_session SET id=12")?;
    assert_eq!(scalar(&s, &source, "SELECT id FROM qa_session")?, "12");
    run("ROLLBACK")?;
    assert_eq!(scalar(&s, &source, "SELECT id FROM qa_session")?, "10");
    let results = run(
        "BEGIN READ WRITE; ALTER TABLE qa_session ADD COLUMN notes text;
         UPDATE qa_session SET id=id+1, notes='ok' RETURNING id, notes;
         SELECT true, current_date, NULL::integer; ROLLBACK;",
    )?;
    assert_eq!(results.len(), 2);
    assert!(!s.status().unwrap().transaction);
    assert_eq!(results[0].rows[0][0], "11");
    assert_eq!(results[0].rows[0][0].kind, Kind::Number);
    assert_eq!(results[0].rows[0][1].kind, Kind::Text);
    assert_eq!(results[1].rows[0][0].kind, Kind::Bool);
    assert_eq!(results[1].temporal(1), Some(crate::db::Temporal::Date));
    assert_eq!(results[1].rows[0][2].kind, Kind::Null);
    assert_eq!(scalar(&s, &source, "SELECT id FROM qa_session")?, "10");
    let plan = run("EXPLAIN (COSTS OFF) SELECT * FROM qa_session")?;
    assert_eq!(plan[0].columns, ["QUERY PLAN"]);
    assert!(!plan[0].rows[0][0].contains("cost="));
    let err = run("SELECT $1::integer").unwrap_err();
    let error = err.downcast_ref::<::postgres::Error>().unwrap();
    assert_eq!(error.code().unwrap().code(), "42P02");
    let (Plan::Postgres(update), _) = s.plan(
        &source,
        &"UPDATE qa_session SET id=77".into(),
        false,
        &Cancel::default(),
    )?
    else {
        unreachable!()
    };
    assert_eq!(update[0]["Plan"]["Operation"], "Update");
    assert_eq!(scalar(&s, &source, "SELECT id FROM qa_session")?, "10");
    let (Plan::Postgres(plan), _) = s.plan(
        &source,
        &"SELECT * FROM qa_session".into(),
        false,
        &Cancel::default(),
    )?
    else {
        unreachable!()
    };
    assert!(plan[0]["Plan"].is_object());
    assert_eq!(scalar(&s, &source, "SELECT pg_backend_pid()")?, id);
    let grid = run("SELECT true, current_date, 12.3::numeric")?.remove(0);
    assert_eq!(grid.rows[0][0].kind, Kind::Bool);
    assert_eq!(grid.rows[0][2].kind, Kind::Number);
    assert!(grid.temporal(1).is_some());
    let mut read: Read = "SELECT current_schema()".into();
    read.schema = Some("public".into());
    assert_eq!(
        s.execute(&source, &read, &Cancel::default())?[0].rows[0][0],
        "public"
    );
    read.sql = "SET search_path = pg_catalog".into();
    s.execute(&source, &read, &Cancel::default())?;
    assert_eq!(
        s.status().unwrap().namespace.current.as_deref(),
        Some("pg_catalog")
    );
    read.sql = "SELECT current_schema()".into();
    assert_eq!(
        s.execute(&source, &read, &Cancel::default())?[0].rows[0][0],
        "pg_catalog"
    );
    read.schema_revision += 1;
    assert_eq!(
        s.execute(&source, &read, &Cancel::default())?[0].rows[0][0],
        "public"
    );
    read.sql = "BEGIN".into();
    s.execute(&source, &read, &Cancel::default())?;
    read.sql = "SELECT 1 / 0".into();
    assert!(s.execute(&source, &read, &Cancel::default()).is_err());
    read.schema = Some("pg_catalog".into());
    read.schema_revision += 1;
    read.sql = "/* restore session */ ROLLBACK;".into();
    s.execute(&source, &read, &Cancel::default())?;
    assert!(!s.status().unwrap().transaction);
    read.sql = "SELECT current_schema()".into();
    assert_eq!(
        s.execute(&source, &read, &Cancel::default())?[0].rows[0][0],
        "pg_catalog"
    );
    assert_eq!(scalar(&s, &source, "SELECT pg_backend_pid()")?, id);
    Ok(())
}

fn mysql_session(engine: Engine) -> Result<()> {
    let source = network(engine)?;
    let s = Session::default();
    let id = scalar(&s, &source, "SELECT CONNECTION_ID()")?;
    let run = |sql: &str| s.execute(&source, &sql.into(), &Cancel::default());
    run("/*!40101 SET @dbhero_qa = 41 */")?;
    assert_eq!(scalar(&s, &source, "SELECT @dbhero_qa+1")?, "42");
    let err = run("SELEC definitely_invalid").unwrap_err();
    assert!(
        matches!(err.downcast_ref::<mysql::Error>(), Some(mysql::Error::MySqlError(e)) if e.code == 1064)
    );
    s.execute(&source, &"SET @dbhero_qa = 123".into(), &Cancel::default())?;
    assert_eq!(scalar(&s, &source, "SELECT @dbhero_qa")?, "123");
    assert_eq!(
        scalar(&Session::default(), &source, "SELECT @dbhero_qa IS NULL")?,
        "1"
    );
    assert_eq!(scalar(&s, &source, "SELECT CONNECTION_ID()")?, id);
    Ok(())
}
#[test]
#[ignore = "Requires MySQL"]
fn mysql_console() -> Result<()> {
    mysql_session(Engine::Mysql)
}
#[test]
#[ignore = "Requires MariaDB"]
fn maria_console() -> Result<()> {
    mysql_session(Engine::Maria)
}

#[cfg(feature = "ui-tests")]
#[gpui::test]
#[ignore = "Requires PostgreSQL"]
fn postgres_run_shortcut(cx: &mut gpui::TestAppContext) {
    use crate::{Root, Workspace, catalog};
    use gpui::{AppContext, ClipboardItem};

    cx.update(crate::init_components);
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let source = postgres().unwrap();
        let catalog = catalog::Prepared::open(&source, &Cancel::default()).unwrap();
        let view = cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
        workspace = Some(view.clone());
        Root::new(view, w, cx)
    });
    let view = workspace.unwrap();
    let run = |sql: &str, cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| {
            let crate::Content::Sql(console) = &view.read(cx).doc().content else {
                unreachable!()
            };
            let editor = console.editor.clone();
            editor.update(cx, |input, cx| input.focus(w, cx));
        });
        cx.write_to_clipboard(ClipboardItem::new_string(sql.into()));
        cx.simulate_keystrokes("secondary-a secondary-v secondary-a secondary-enter");
        crate::run::wait_for_console(&view, cx);
    };
    run("EXPLAIN (COSTS OFF) SELECT 42;", cx);
    view.read_with(cx, |v, _| {
        let output = &v.doc().output;
        assert!(!output.plan.visible);
        assert_eq!(output.grid.columns, ["QUERY PLAN"]);
        assert!(!output.grid.rows[0][0].contains("cost="));
    });
    run(
        "BEGIN READ WRITE; CREATE TEMP TABLE qa_shortcut(i int); INSERT INTO qa_shortcut VALUES (2);",
        cx,
    );
    run("EXPLAIN ANALYZE UPDATE qa_shortcut SET i=i+1;", cx);
    run("SELECT i FROM qa_shortcut;", cx);
    view.read_with(cx, |v, _| assert_eq!(v.doc().output.grid.rows[0][0], "3"));
    run("SELECT 1/0;", cx);
    view.read_with(cx, |v, _| {
        assert!(
            v.doc()
                .output
                .error
                .as_ref()
                .unwrap()
                .message
                .contains("22012")
        );
        assert!(v.doc().session_status().unwrap().transaction);
    });
    run("ROLLBACK;", cx);
    view.read_with(cx, |v, _| {
        assert!(v.doc().output.error.is_none());
        assert!(!v.doc().session_status().unwrap().transaction);
    });
}
