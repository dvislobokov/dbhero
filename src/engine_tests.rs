//! Integration tests that combine the engine with app-level modules.
use crate::run::execute_batch;
use anyhow::Result;
use dbhero_core::Dialect;
use dbhero_editor::Statement;
use dbhero_engine::catalog;
use dbhero_engine::console::{Plan, Session};
use dbhero_engine::lab::{network, postgres};
use dbhero_engine::server::Engine;
use dbhero_engine::{Cancel, Read, Source};
use dbhero_sql::catalog::{COL, IDX, KEY, REFS};
use dbhero_sql::context;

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
    let statements = context::batches(script, Dialect::Ms)
        .into_iter()
        .map(|range| Statement::plain(script[range].into()))
        .collect();
    let (_, problem) = execute_batch(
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
        let plan = dbhero_grid::explain::mssql::parse(xml, sql.to_owned())?;
        assert!(!plan.nodes.is_empty());
        assert_eq!(plan.sql, sql);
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

#[cfg(feature = "ui-tests")]
#[gpui::test]
#[ignore = "Requires SQL Server"]
fn mssql_console_plan_confirmation(cx: &mut gpui::TestAppContext) {
    use crate::{Root, Workspace, catalog, run, tr};
    use dbhero_grid::explain::PlanState;
    use gpui::AppContext;

    cx.update(crate::init_components);
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let source = network(Engine::Ms).unwrap();
        let catalog = catalog::Prepared::open(&source, &Cancel::default()).unwrap();
        let view = cx.new(|cx| Workspace::new(source, catalog, Default::default(), false, w, cx));
        workspace = Some(view.clone());
        Root::new(view, w, cx)
    });
    let view = workspace.unwrap();
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.add_console(
                "SELECT v.x FROM (VALUES (3), (2)) AS v(x) ORDER BY v.x;".into(),
                None,
                w,
                cx,
            );
        })
    });
    let request = |actual, cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| view.update(cx, |s, cx| s.request_batch(run::Mode::Plan(actual), w, cx)));
        cx.run_until_parked();
    };
    request(true, cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer(tr::cancel());
    cx.run_until_parked();
    view.read_with(cx, |s, _| assert!(!s.doc().output.plan.available()));

    for actual in [false, true] {
        request(actual, cx);
        assert_eq!(cx.has_pending_prompt(), actual);
        if actual {
            cx.simulate_prompt_answer(tr::run());
        }
        run::wait_for_console(&view, cx);
        view.read_with(cx, |s, _| {
            let panel = &s.doc().output.plan;
            assert!(s.doc().is_sql() && panel.visible);
            match &panel.state {
                PlanState::Ready(plan) => {
                    assert_eq!(plan.raw.contains("RunTimeCountersPerThread"), actual);
                }
                PlanState::Failed(e) => panic!("SQL Server plan failed: {e}"),
                _ => panic!("plan was not published"),
            }
        });
        assert!(cx.debug_bounds("plan-operator-0").is_some());
    }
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

#[test]
fn long_scripts_reach_late_errors_and_leave_the_session_open() -> Result<()> {
    let source = Source::demo();
    let session = Session::default();
    let cancel = Cancel::default();
    let n = 64 + 15;
    let mut script = vec![Statement::plain(
        "CREATE TEMP TABLE changes_made(i int)".into(),
    )];
    script.extend((0..n).map(|_| Statement::plain("INSERT INTO changes_made VALUES (1)".into())));
    script.push(Statement::plain("SELECT * FROM no_such_table".into()));
    script.push(Statement::plain("DELETE FROM changes_made".into()));
    let (sets, error) = execute_batch(&source, Some(&session), script, &cancel, None);
    assert_eq!(sets.len(), 64);
    let error = error.unwrap();
    assert!(error.message.contains("no_such_table"));
    assert!(error.message.contains(&(n + 2).to_string()));
    let rows = session.execute(
        &source,
        &"SELECT count(*) FROM changes_made".into(),
        &cancel,
    )?;
    assert_eq!(rows[0].rows[0][0].text, n.to_string());
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "Requires the isolated PostgreSQL fixture without SELECT on pg_class"]
fn restricted_object_catalog() -> Result<()> {
    let source = postgres()?;
    let cancel = Cancel::default();
    let catalog = crate::catalog::Prepared::open(&source, &cancel)?;
    assert!(catalog.state.refresh_error.is_some());
    assert!(catalog.tables.is_empty());
    assert_eq!(catalog.state.namespace.database, source.label());
    let session = Session::default();
    let run = |sql: &str| session.execute(&source, &sql.into(), &cancel);
    assert_eq!(run("SELECT 41+1")?[0].rows[0][0], "42");
    let mut scoped: Read = "SELECT current_schema()".into();
    scoped.schema = Some("public".into());
    assert_eq!(
        session.execute(&source, &scoped, &cancel)?[0].rows[0][0],
        "public"
    );
    let error = run("SELECT * FROM pg_catalog.pg_class").unwrap_err();
    let code = error.downcast_ref::<postgres::Error>().unwrap().code();
    assert_eq!(
        code,
        Some(&postgres::error::SqlState::INSUFFICIENT_PRIVILEGE)
    );
    assert_eq!(run("SELECT 2")?[0].rows[0][0], "2");
    Ok(())
}

#[test]
#[ignore = "Requires db-hero-lab"]
fn postgres_lab() {
    let profile = crate::profiles::Store::default()
        .list()
        .unwrap()
        .into_iter()
        .find(|item| item.name == "Стенд DB Hero")
        .expect("Сохраните профиль стенда");
    let source = profile.prepare(&profile.read_secrets().unwrap()).unwrap();
    let estimate = dbhero_engine::pg::explain(&source, "SELECT 1", false).unwrap();
    assert!(estimate[0]["Plan"]["Actual Rows"].is_null());
    let actual =
        dbhero_engine::pg::explain(&source, "SELECT generate_series(1, 240)", true).unwrap();
    assert_eq!(actual[0]["Plan"]["Actual Rows"], 240);
    assert!(dbhero_engine::pg::explain(&source, "SELECT 1; SELECT 2", true).is_err());
    let mut previous = None;
    for sql in [
        include_str!("../dev/explain-index.sql"),
        include_str!("../dev/explain-scan.sql"),
    ] {
        let (analyze, query) = crate::explain::prefix(sql).unwrap();
        assert!(analyze);
        let query = query.trim().trim_end_matches(';');
        let plan = dbhero_engine::pg::explain(&source, query, true).unwrap();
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
    use dbhero_export::{Format, Progress, Rows, save};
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
    let result = source.query(dbhero_engine::SAMPLE).unwrap();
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
#[ignore = "Requires isolated PostgreSQL fixture"]
fn pg_scopes_autocomplete() -> Result<()> {
    dbhero_editor::verify_scopes(postgres()?);
    Ok(())
}

#[test]
#[ignore = "Requires db-hero-lab"]
fn postgres_lab_editor() {
    let profile = crate::profiles::Store::default()
        .list()
        .unwrap()
        .into_iter()
        .find(|p| p.name == "Стенд DB Hero")
        .unwrap();
    dbhero_editor::verify_pg_source(profile.prepare(&profile.read_secrets().unwrap()).unwrap());
}
