use super::*;

#[test]
fn tabs_keep_temporary_tables_and_transactions_separate() -> Result<()> {
    let source = Source::demo();
    let a = Session::default();
    let b = Session::default();
    let run =
        |session: &Session, sql: &str| session.execute(&source, &sql.into(), &Cancel::default());
    run(&a, "CREATE TEMP TABLE private(id INTEGER);")?;
    run(&a, "BEGIN")?;
    run(&a, "INSERT INTO private VALUES(42)")?;
    assert!(a.status().unwrap().transaction);
    assert_eq!(run(&a, "SELECT * FROM private")?[0].rows[0][0], "42");
    assert!(run(&b, "SELECT * FROM private").is_err());
    run(&a, "ROLLBACK")?;
    assert!(!a.status().unwrap().transaction);
    assert!(run(&a, "SELECT * FROM private")?[0].rows.is_empty());
    run(
        &a,
        "INSERT INTO private VALUES(11); BEGIN; UPDATE private SET id=23; COMMIT;",
    )?;
    assert_eq!(
        run(&a, "DELETE FROM private RETURNING id")?[0].rows[0][0],
        "23"
    );
    Ok(())
}

#[test]
fn result_retention_never_truncates_a_driver_batch() -> Result<()> {
    let source = Source::demo();
    let session = Session::default();
    let cancel = Cancel::default();
    let n = RESULT_LIMIT + 10;
    let mut sql = "CREATE TEMP TABLE counter(id INTEGER);".to_string();
    sql.push_str(&"INSERT INTO counter VALUES(1) RETURNING rowid;".repeat(n));
    sql.push_str("SELECT count(*) FROM counter;");
    let mut query: Read = sql.into();
    query.limit = 1;
    let (sender, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let sets = session.execute_streaming(
        &source,
        &query,
        &cancel,
        Some(FirstPages { base: 0, sender }),
    )?;
    assert_eq!(sets.len(), RESULT_LIMIT);
    assert_eq!(sets[0].result_index, n + 1 - RESULT_LIMIT);
    assert_eq!(sets.last().unwrap().result_index, n);
    assert_eq!(sets.last().unwrap().rows[0][0].text, n.to_string());
    for i in 0..RESULT_LIMIT {
        assert_eq!(rx.try_recv()?.0, i);
    }
    assert!(rx.try_recv().is_err());
    Ok(())
}

#[test]
fn in_memory_pages_and_full_scan_share_snapshot_rows() -> Result<()> {
    let source = Source::demo();
    let cancel = Cancel::default();
    let mut results = Results::new(4, Namespace::default());
    results.columns(vec!["date".into(), "payload".into()])?;
    results.temporal_columns(vec![Some(Temporal::Date), None]);
    for i in 1..=4 {
        results.row(vec![
            Cell::new(format!("2026-01-0{i}"), Kind::Text),
            Cell::new("я".repeat(28_000), Kind::Text),
        ])?;
    }
    let first = results.finish()?.remove(0);
    let short = source.page(
        Read {
            offset: 1,
            limit: 2,
            ..first.request.clone()
        },
        &cancel,
    )?;
    assert_eq!(short.rows.len(), 2);
    assert!(short.truncated);
    assert_eq!(short.temporal(0), Some(Temporal::Date));
    assert!(Arc::ptr_eq(&short.rows[0], &first.rows[1]));
    assert!(Arc::ptr_eq(&short.rows[1], &first.rows[2]));

    let mut all = Grid::default();
    source.scan(&short.request, false, &cancel, &mut all)?;
    let mut restored = source.page(
        Read {
            offset: 0,
            limit: 4,
            ..short.request
        },
        &cancel,
    )?;
    for grid in [&restored, &all] {
        assert_eq!(grid.rows.len(), 4);
        assert!(!grid.truncated);
        for (row, original) in grid.rows.iter().zip(&first.rows) {
            assert!(Arc::ptr_eq(row, original));
        }
    }
    Arc::make_mut(&mut restored.rows[0])[0] = Cell::null();
    assert_eq!(
        source.page(restored.request, &cancel)?.rows[0][0],
        "2026-01-01"
    );
    Ok(())
}

#[test]
fn pages_and_export_never_replay_a_mutating_statement() -> Result<()> {
    let source = Source::demo();
    let session = Session::default();
    let cancel = Cancel::default();
    session.execute(
        &source,
        &"CREATE TEMP TABLE once_only(id INTEGER, note TEXT)".into(),
        &cancel,
    )?;
    let mut read:Read = "WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id+1 FROM seq WHERE id < 1234) INSERT INTO once_only SELECT id, 'я' || char(10) || '🇬🇧' FROM seq RETURNING id, note, NULL, X'ff00';".into();
    read.limit = 3;
    let mut sets = session.execute(&source, &read, &cancel)?;
    let first = sets.remove(0);
    assert!(first.request.sql.is_empty());
    assert!(first.truncated);
    let mut page = first.request.clone();
    page.offset = 1200;
    page.limit = 100;
    let last = source.page(page.clone(), &cancel)?;
    assert!(!last.truncated);
    assert_eq!(last.rows.len(), 34);
    assert_eq!(last.rows[0][0], "1201");
    assert_eq!(last.rows[0][1], "я\n🇬🇧");
    assert_eq!(last.rows[0][2].kind, Kind::Null);
    assert_eq!(last.rows[0][3].kind, Kind::Binary);
    let mut export = Grid::default();
    source.scan(&page, false, &cancel, &mut export)?;
    assert_eq!(export.rows.len(), 1234);
    assert_eq!(
        session.execute(&source, &"SELECT count(*) FROM once_only".into(), &cancel)?[0].rows[0][0],
        "1234"
    );
    drop(session);
    page.offset = 1;
    page.limit = 2;
    assert_eq!(source.page(page, &cancel)?.rows[0][0], "2");
    Ok(())
}

#[test]
fn canceled_request_does_not_run_on_the_next_dispatch() -> Result<()> {
    let session = Session::default();
    let source = Source::demo();
    let stop = Cancel::default();
    stop.request();
    assert!(
        session
            .execute(
                &source,
                &"CREATE TEMP TABLE should_not_exist(id int)".into(),
                &stop
            )
            .is_err()
    );
    assert!(session.status().is_none());
    let grid = session.execute(
        &source,
        &"SELECT count(*) FROM sqlite_temp_master WHERE name='should_not_exist'".into(),
        &Cancel::default(),
    )?;
    assert_eq!(grid[0].rows[0][0], "0");
    Ok(())
}

#[test]
fn first_pages_are_sent_once_before_eof_and_share_final_rows() -> Result<()> {
    let (sender, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut out = Results::new(2, Namespace::fixed("demo".into(), "main".into()));
    out.pages = Some(FirstPages { base: 2, sender });
    out.columns(vec!["n".into()])?;
    out.row(vec![Cell::new("one", Kind::Text)])?;
    assert!(rx.try_recv().is_err());
    out.row(vec![Cell::new("two", Kind::Text)])?;
    let (i, first) = rx.try_recv()?;
    assert_eq!(i, 2);
    assert_eq!(first.rows.len(), 2);
    assert_eq!(first.request.limit, 2);
    assert!(first.request.snapshot.is_none() && first.request.sql.is_empty());
    assert_eq!(first.request.expected.as_ref(), Some(&out.namespace));
    for _ in 0..500 {
        out.row(vec![Cell::new("later", Kind::Text)])?;
    }
    assert!(rx.try_recv().is_err());
    out.columns(vec!["second".into()])?;
    for _ in 0..2 {
        out.row(vec![Cell::new("ok", Kind::Text)])?;
    }
    assert_eq!(rx.try_recv()?.0, 3);
    let sets = out.finish()?;
    assert!(Arc::ptr_eq(&sets[0].rows[1], &first.rows[1]));
    assert!(sets[0].truncated && sets[0].request.snapshot.is_some());
    assert!(!sets[1].truncated);
    Ok(())
}

#[test]
fn cancel_after_first_page_preserves_the_sqlite_session() -> Result<()> {
    let source = Source::demo();
    let session = Session::default();
    let stop = Cancel::default();
    let (sender, mut rx) = tokio::sync::mpsc::unbounded_channel();
    session.execute(
        &source,
        &"CREATE TEMP TABLE saved(id INTEGER)".into(),
        &stop,
    )?;
    std::thread::scope(|scope| -> Result<()> {
        let handle = scope.spawn(|| {
            let mut query: Read = "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<1000000) SELECT i FROM seq".into();
            query.limit = 3;
            session.execute_streaming(&source, &query, &stop, Some(FirstPages{base:0,sender}))
        });
        let (index, page) = rx.blocking_recv().context("missing preview")?;
        stop.request();
        assert_eq!(index, 0);
        assert_eq!(page.rows.len(), 3);
        assert_eq!(page.rows[2][0], "3");
        assert!(handle.join().unwrap().is_err());
        Ok(())
    })?;
    let sets = session.execute(
        &source,
        &"SELECT count(*) FROM saved".into(),
        &Cancel::default(),
    )?;
    assert_eq!(sets[0].rows[0][0], "0");
    Ok(())
}
