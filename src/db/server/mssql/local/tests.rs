use super::*;

#[test]
fn shared_memory_is_local_only() -> Result<()> {
    for name in [".", "localhost", "(local)", "127.0.0.1"] {
        assert_eq!(instance(name)?, "lpc:.");
    }
    assert_eq!(instance(r".\SQLEXPRESS")?, r"lpc:.\SQLEXPRESS");
    for invalid in [
        r".\foo\bar",
        r".\bad;Server=tcp:other",
        "192.0.2.1",
        "localhost,1433",
        "tcp:.",
        r".\",
        "lpc:remote",
    ] {
        assert!(instance(invalid).is_err(), "{invalid}");
    }
    let mut dst = String::new();
    attribute(&mut dst, "Database", "a};UID=other;")?;
    assert_eq!(dst, "Database={a}};UID=other;};");
    assert!(attribute(&mut dst, "Database", "bad\0").is_err());
    Ok(())
}

#[test]
#[ignore = "Requires a test SQL Server ODBC connection, only creates local temporary objects"]
fn odbc_batches_and_parameters() -> Result<()> {
    let connection = Zeroizing::new(std::env::var("DBHERO_ODBC_TEST_CONNECTION")?);
    let db = odbc_api::environment()?
        .connect_with_connection_string(&connection, ConnectionOptions::default())?;
    let mut session = Session {
        db,
        timeout: Some(Duration::from_secs(8)),
    };
    let args = ["O'Brien; Привет", "二"];
    let result = session.metadata("SELECT @P1, @P2, @P1, N'a''b'", &args)?;
    assert_eq!(
        result[0],
        ["O'Brien; Привет", "二", "O'Brien; Привет", "a'b"]
    );
    session.command("CREATE TABLE #qa(id int, label nvarchar(120), payload varbinary(8))")?;
    let blob = Cell::binary(&[0, 255, 1]);
    let params = vec![
        Box::new("Привет".into_parameter()) as Param,
        Box::new(vec![0u8, 255, 1].into_parameter()) as Param,
    ];
    let sql = parameterized(
        "INSERT INTO #qa VALUES (1,@P1,@P2)",
        ["nvarchar(max)", "varbinary(max)"].into_iter(),
    );
    let count = session.run(
        &sql,
        &params,
        &Cancel::default(),
        &mut Grid::default(),
        session.timeout,
    )?;
    assert_eq!(count, 1);
    let mut grid = Grid::default();
    session.batch(
        "UPDATE #qa SET id=2; SELECT id,label,payload,CAST(NULL AS int),CAST(1 AS bit) FROM #qa",
        &Cancel::default(),
        &mut grid,
    )?;
    assert_eq!(grid.rows[0][0], "2");
    assert_eq!(grid.rows[0][1], "Привет");
    assert_eq!(grid.rows[0][2], blob);
    assert_eq!(grid.rows[0][3].kind, Kind::Null);
    assert_eq!(grid.rows[0][4], Cell::new("t", Kind::Bool));
    let mut out = crate::db::console::Results::new(1, Namespace::default());
    session.batch("SELECT 1; SELECT 2;", &Cancel::default(), &mut out)?;
    let sets = out.finish()?;
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[1].rows[0][0], "2");
    let cancel = Cancel::default();
    let stop = cancel.clone();
    let interrupt = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        stop.request();
    });
    let start = std::time::Instant::now();
    let result = session.batch("WAITFOR DELAY '00:00:10';", &cancel, &mut Grid::default());
    interrupt.join().unwrap();
    assert!(result.is_err());
    assert!(start.elapsed() < Duration::from_secs(6));
    assert_eq!(
        session.metadata("SELECT label FROM #qa", &[])?[0][0],
        "Привет"
    );
    session.command("DROP TABLE #qa")?;
    Ok(())
}

#[test]
#[ignore = "Requires a local Windows SQL Server instance and Microsoft ODBC 17/18"]
fn integrated_shared_memory() -> Result<()> {
    let options = Options {
        host: std::env::var("DBHERO_LOCAL_INSTANCE")?,
        port: 1433,
        database: String::new(),
        windows_auth: true,
        shared_memory: true,
        tls: Tls::Disable,
        ca: None,
        connect_timeout: 6,
        statement_timeout: 8000,
    };
    let source = options.prepare(Engine::Ms, "", "")?;
    // Exercise repeated @P1 parameters in the catalog query over ODBC too.
    let search = source.search_catalog("dbhero_missing_table_7741", 0, &Cancel::default())?;
    assert!(search.hits.is_empty());
    let grid = source.query(
        "SELECT CONVERT(nvarchar(40),CONNECTIONPROPERTY('net_transport')),ORIGINAL_LOGIN(),DB_NAME(),
                CONVERT(nvarchar(40),CONNECTIONPROPERTY('auth_scheme')),
                CONVERT(nvarchar(20),SERVERPROPERTY('ProductMajorVersion'))",
    )?;
    assert!(grid.rows[0][0].text.eq_ignore_ascii_case("shared memory"));
    assert!(!grid.rows[0][1].text.is_empty());
    assert_eq!(grid.rows[0][2].text, source.label());
    assert!(matches!(
        grid.rows[0][3].text.as_str(),
        "NTLM" | "KERBEROS" | "NEGOTIATE"
    ));
    if let Ok(account) = std::env::var("DBHERO_EXPECTED_WINDOWS_USER") {
        assert!(grid.rows[0][1].text.eq_ignore_ascii_case(&account));
        assert_eq!(grid.rows[0][4], "15");
        eprintln!("Verified SQL Server 2019, current Windows account, Shared Memory");
    }
    let session = crate::db::console::Session::default();
    let cancel = Cancel::default();
    session.execute(
        &source,
        &"CREATE TABLE #qa_session(n int); INSERT INTO #qa_session VALUES(42);".into(),
        &cancel,
    )?;
    let result = session.execute(&source, &"SELECT n FROM #qa_session".into(), &cancel)?;
    assert_eq!(result[0].rows[0][0], "42");
    Ok(())
}
