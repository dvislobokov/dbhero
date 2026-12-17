use super::*;
use crate::db::{browse::Browse, server::Engine};

fn open(src: &Source, schema: &str, table: &str) -> Result<Buffer> {
    let table = src.describe(schema, table)?;
    let page = src.page(
        Browse::default().request(src, &table, 50)?,
        &Cancel::default(),
    )?;
    Buffer::new(src, &table, Arc::new(page))
}
fn text(s: &str) -> Cell {
    Cell::new(s, Kind::Text)
}
fn number(n: i32) -> Cell {
    Cell::new(n.to_string(), Kind::Number)
}

#[test]
fn inline_edits_merge_validate_and_restore_original_cells() -> Result<()> {
    let src = Source::demo();
    let mut b = open(&src, "main", "customers")?;
    b.put_cell(0, 1, text("Updated"))?;
    b.put_cell(0, 3, text(""))?;
    assert_eq!(b.change(0).unwrap().values.len(), 2);
    assert_eq!(b.page().rows[0][3].kind, Kind::Text);
    b.put_cell(0, 3, Cell::null())?;
    assert_eq!(b.page().rows[0][3].kind, Kind::Null);
    assert_eq!(b.page().rows[0][1], "Updated");
    assert!(b.put_cell(0, 0, number(99)).is_err());
    assert!(b.put_cell(0, 1, Cell::null()).is_err());
    assert!(
        b.target.fields[4]
            .parse("not-a-number", Dialect::Sqlite)
            .is_err()
    );
    b.put_cell(0, 3, b.original.rows[0][3].clone())?;
    b.put_cell(0, 1, b.original.rows[0][1].clone())?;
    assert!(b.changes.is_empty());
    let inserted = b.put(None, BTreeMap::from([(1, text("New"))]))?;
    b.put_cell(inserted, 4, number(35))?;
    assert_eq!(b.change(inserted).unwrap().action, Action::Insert);
    assert_eq!(b.change(inserted).unwrap().values.len(), 2);
    b.delete(inserted)?;
    b.delete(0)?;
    assert!(b.put_cell(0, 1, text("deleted")).is_err());
    b.undo(0);
    assert!(b.changes.is_empty());
    Ok(())
}

#[test]
fn demo_commit_and_local_undo() -> Result<()> {
    let source = Source::demo();
    let mut b = open(&source, "main", "customers")?;
    assert!(b.target.fields[0].defaulted);
    assert!(b.put(Some(0), BTreeMap::from([(0, number(55))])).is_err());
    assert!(b.put(None, BTreeMap::new()).is_err());
    b.put(Some(0), BTreeMap::from([(1, text("New"))]))?;
    b.put(Some(0), BTreeMap::from([(1, text("Updated"))]))?;
    assert_eq!(b.changes.len(), 1);
    assert!(Arc::ptr_eq(&b.page().rows[1], &b.original.rows[1]));
    assert_eq!(
        source.query("SELECT name FROM customers WHERE id=1")?.rows[0][0],
        "Анна Иванова"
    );
    b.undo(0);
    assert!(Arc::ptr_eq(&b.page(), &b.original));
    let first = b.put(None, BTreeMap::from([(1, text("remove"))]))?;
    b.put(None, BTreeMap::from([(1, text("insert"))]))?;
    b.delete(first)?;
    assert_eq!(b.page().rows[first][1], "insert");
    b.put(Some(0), BTreeMap::from([(1, text("New"))]))?;
    assert_eq!(b.plan()?.apply()?, 2);
    assert_eq!(
        source.query("SELECT name FROM customers WHERE id=1")?.rows[0][0],
        "New"
    );
    assert_eq!(
        source.query("SELECT name FROM customers WHERE id=13")?.rows[0][0],
        "insert"
    );
    assert_eq!(source.query("SELECT count(*) FROM audit")?.rows[0][0], "1");
    assert_eq!(
        Source::demo().query("SELECT count(*) FROM customers")?.rows[0][0],
        "12"
    );
    let mut guard = open(&source, "main", "customers")?;
    guard.put(Some(0), BTreeMap::from([(1, text("must roll back"))]))?;
    guard.delete(1)?;
    assert!(guard.plan()?.apply().is_err());
    assert_eq!(
        source.query("SELECT name FROM customers WHERE id=1")?.rows[0][0],
        "New"
    );
    assert!(open(&source, "main", "audit").is_err());
    assert!(open(&source, "main", "top_customers").is_err());
    assert!(source.query("DELETE FROM customers").is_err());
    let t = source.describe("main", "customers")?;
    let sql = source.query("SELECT * FROM customers")?;
    assert!(Buffer::new(&source, &t, Arc::new(sql)).is_err());
    Ok(())
}
#[test]
fn sqlite_transactions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("edit.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch("CREATE TABLE qa_edits(id INTEGER, tag TEXT, label TEXT NOT NULL, note TEXT DEFAULT 'new', raw BLOB, next_id INTEGER AS (id+1) STORED, PRIMARY KEY(id,tag));
    INSERT INTO qa_edits(id,tag,label,raw) VALUES (1,'a','first',X'00ff'),(1,'b','second',NULL),(2,'b','third',NULL);")?;
    let src = Source::File(path);
    transaction_scenarios(&src, "main")?;
    let mut b = open(&src, "main", "qa_edits")?;
    b.delete(0)?;
    db.execute_batch("ALTER TABLE qa_edits ADD COLUMN extra TEXT")?;
    assert!(b.plan()?.apply().is_err());
    assert_eq!(src.query("SELECT count(*) FROM qa_edits")?.rows[0][0], "3");
    Ok(())
}
#[test]
fn nullable_key_and_hostile_identifiers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("name.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(
        r#"CREATE TABLE "a""; --"("s]p" text PRIMARY KEY, "select" TEXT);
    INSERT INTO "a""; --" VALUES(NULL,'abc'), ('k','abc');"#,
    )?;
    let src = Source::File(path);
    let mut b = open(&src, "main", "a\"; --")?;
    assert!(b.delete(0).is_err());
    b.put(Some(1), BTreeMap::from([(1, text("x' --"))]))?;
    assert_eq!(b.plan()?.apply()?, 1);
    Ok(())
}

fn isolated(src: Source, schema: &str) -> Result<()> {
    ensure!(
        std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
            && src.label() == "dbhero_test",
        "Use the isolated driver test script"
    );
    transaction_scenarios(&src, schema).with_context(|| src.dialect().label())
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_postgres() -> Result<()> {
    isolated(lab::postgres()?, "public")
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_maria() -> Result<()> {
    isolated(lab::network(Engine::Maria)?, "dbhero_test")
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_mysql() -> Result<()> {
    isolated(lab::network(Engine::Mysql)?, "dbhero_test")
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_mssql() -> Result<()> {
    isolated(lab::network(Engine::Ms)?, "dbo")
}

fn transaction_scenarios(src: &Source, schema: &str) -> Result<()> {
    let open = || open(src, schema, "qa_edits");
    let mut b = open()?;
    assert_eq!(b.target.keys, [0, 1]);
    assert!(b.target.fields[5].generated);
    assert!(b.put(Some(1), BTreeMap::from([(5, number(123))])).is_err());
    let row = |id, tag| BTreeMap::from([(0, number(id)), (1, text(tag)), (2, text("new row"))]);
    let user_text = "ю' ); DELETE FROM qa_edits; -- ; ? @P2";
    b.put(
        Some(0),
        BTreeMap::from([
            (2, text(user_text)),
            (3, Cell::null()),
            (4, Cell::binary(&[0x01, 0xfa])),
        ]),
    )?;
    b.delete(1)?;
    b.put(None, row(3, "c"))?;
    let plan = b.plan()?;
    let preview = plan.preview();
    for keyword in ["INSERT INTO", "DELETE FROM", "UPDATE", "WHERE"] {
        assert!(preview.contains(keyword));
    }
    assert!(!plan.statements[0].write.sql.contains(user_text));
    assert_eq!(plan.apply()?, 3);
    let mut fresh = open()?;
    let rows = &fresh.original.rows;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0][2], user_text);
    assert_eq!(rows[0][3].kind, Kind::Null);
    assert_eq!(bytes(&rows[0][4])?, [0x01, 0xfa]);
    assert_eq!(rows[1][2], "third");
    assert_eq!(rows[2][3], "new");
    assert_eq!(rows[2][5], "4");

    // A duplicate key in the third statement must roll back the first two.
    let mut bad = fresh.clone();
    bad.put(Some(0), BTreeMap::from([(2, text("bad"))]))?;
    bad.delete(2)?;
    bad.put(None, row(2, "b"))?;
    let failure = bad.plan()?.apply().unwrap_err();
    assert!(failure.to_string().contains('3'), "{failure:#}");
    assert_eq!(open()?.original.rows, fresh.original.rows);

    // Another session changes an unrelated column. Even deleting that row
    // must detect the stale snapshot and roll back the preceding insertion.
    let mut other = fresh.clone();
    other.put(Some(0), BTreeMap::from([(3, text(""))]))?;
    other.plan()?.apply()?;
    fresh.put(None, row(4, "z"))?;
    fresh.delete(0)?;
    let conflict = fresh.plan()?.apply().unwrap_err();
    assert!(
        format!("{conflict:#}").contains(tr::edit_conflict()),
        "{conflict:#}"
    );
    let reread = open()?;
    assert_eq!(reread.original.rows.len(), 3);
    assert_eq!(reread.original.rows[0][3], "");
    assert_eq!(reread.original.rows[0][3].kind, Kind::Text);
    assert!(src.query("DELETE FROM qa_edits WHERE 1=0").is_err());
    Ok(())
}
