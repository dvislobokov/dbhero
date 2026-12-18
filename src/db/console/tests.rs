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
