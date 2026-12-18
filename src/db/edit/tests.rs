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
fn rejected_enum_and_json_writes_do_not_replace_a_valid_draft() -> Result<()> {
    let src = Source::demo();
    let mut buffer = open(&src, "main", "customers")?;
    buffer.target.fields[1].editor = Editor::mysql("enum('A','a,b','it''s','NULL','')");
    buffer.target.fields[2].editor = Editor::Json(JsonRoot::Any);
    buffer.put_cell(0, 1, text("a,b"))?;
    assert!(buffer.put_cell(0, 1, text("a")).is_err());
    assert!(buffer.put_cell(0, 1, text(" a,b")).is_err());
    assert!(buffer.put_cell(0, 1, number(1)).is_err());
    assert!(buffer.put_cell(0, 2, text("{")).is_err());
    assert_eq!(buffer.change(0).unwrap().values[&1], "a,b");
    buffer.put_cell(0, 2, text("null"))?;
    assert_ne!(buffer.change(0).unwrap().values[&2].kind, Kind::Null);
    buffer.put_cell(0, 2, Cell::null())?;
    assert_eq!(buffer.change(0).unwrap().values[&2].kind, Kind::Null);
    Ok(())
}

#[test]
fn sqlite_json_documents() -> Result<()> {
    let src = Source::demo();
    src.sqlite_for_write()?.execute_batch(
        "CREATE TABLE qa_documents(id INTEGER PRIMARY KEY, payload JSON);
         INSERT INTO qa_documents VALUES(1,'{\"items\":[{\"id\":42}]}');",
    )?;
    documents(&src, "main")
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
    assert_eq!(
        b.target.fields[4].parse("not-a-number", Dialect::Sqlite)?,
        text("not-a-number")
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
    b.put(Some(0), BTreeMap::from([(0, number(55))]))?;
    assert!(b.plan()?.preview().contains("WHERE \"id\" = ?"));
    b.undo(0);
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
    assert!(open(&source, "main", "audit")?.target.keys.is_empty());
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
    b.delete(0)?;
    assert!(b.plan()?.preview().contains(" IS NULL"));
    b.put(Some(1), BTreeMap::from([(1, text("x' --"))]))?;
    assert_eq!(b.plan()?.apply()?, 2);
    Ok(())
}

#[test]
fn sqlite_empty_table_and_ambiguous_rows() -> Result<()> {
    let src = Source::demo();
    src.sqlite_for_write()?.execute_batch(
        "CREATE TABLE qa_keyless(id INTEGER GENERATED ALWAYS AS (length(sample)) STORED, sample JSON);
         CREATE TABLE qa_duplicates(label TEXT, note TEXT);
         INSERT INTO qa_duplicates VALUES ('same',NULL),('same',NULL);"
    )?;
    keyless_scenarios(&src, "main")
}

fn keyless_scenarios(src: &Source, schema: &str) -> Result<()> {
    let load = || open(src, schema, "qa_keyless");
    let mut b = load()?;
    assert!(b.original.rows.is_empty() && b.target.keys.is_empty());
    assert!(b.target.fields[1].editor.json_root().is_some());
    let first = b.put(None, BTreeMap::new())?;
    let second = b.put(None, BTreeMap::new())?;
    b.put_cell(second, 1, text(r#"{"x":"quoted ' value"}"#))?;
    b.delete(first)?;
    assert_eq!(b.change(0).unwrap().action, Action::Insert);
    let plan = b.plan()?;
    assert!(plan.preview().contains("INSERT INTO"));
    assert!(!plan.statements[0].write.sql.contains("id"));
    assert_eq!(plan.apply()?, 1);
    let mut saved = load()?;
    assert_eq!(saved.original.rows.len(), 1);
    assert_ne!(saved.original.rows[0][0].kind, Kind::Null);
    let mut stale = saved.clone();
    saved.put_cell(0, 1, text(r#"{"x":42}"#))?;
    let update = saved.plan()?;
    assert!(!update.statements[0].write.sql.contains("quoted"));
    assert_eq!(update.apply()?, 1);
    stale.delete(0)?;
    let conflict = stale.plan()?.apply().unwrap_err();
    assert!(
        format!("{conflict:#}").contains(tr::edit_conflict()),
        "{conflict:#}"
    );
    let mut saved = load()?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&saved.original.rows[0][1])?["x"],
        42
    );
    saved.delete(0)?;
    saved.put(None, BTreeMap::new())?;
    assert_eq!(saved.plan()?.apply()?, 2);
    let mut saved = load()?;
    assert_eq!(saved.original.rows[0][1].kind, Kind::Null);
    saved.delete(0)?;
    assert!(saved.plan()?.preview().contains(" IS NULL"));
    saved.plan()?.apply()?;
    assert!(load()?.original.rows.is_empty());

    // The matching rows may be on different pages. Check uniqueness in
    // the database and roll back all earlier work in this batch as well.
    let duplicates = || open(src, schema, "qa_duplicates");
    let mut d = duplicates()?;
    for remove in [false, true] {
        d.put(None, BTreeMap::from([(0, text("roll back"))]))?;
        if remove {
            d.delete(0)?;
        } else {
            d.put_cell(0, 1, text("ambiguous"))?;
        }
        let error = d.plan()?.apply().unwrap_err();
        assert!(
            format!("{error:#}").contains(tr::edit_ambiguous()),
            "{error:#}"
        );
        assert_eq!(d.original.rows, duplicates()?.original.rows);
        d.changes.clear();
    }
    Ok(())
}

fn isolated(src: Source, schema: &str) -> Result<()> {
    ensure!(
        std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
            && src.label() == "dbhero_test",
        "Use the isolated driver test script"
    );
    keyless_scenarios(&src, schema).with_context(|| src.dialect().label())?;
    transaction_scenarios(&src, schema).with_context(|| src.dialect().label())
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_postgres() -> Result<()> {
    let src = lab::postgres()?;
    isolated(src.clone(), "public")?;

    // Explicit overrides are sent to PostgreSQL. Untouched identity columns
    // were omitted in keyless_scenarios, just like the toolbar's blank draft.
    let mut draft = open(&src, "public", "qa_keyless")?;
    draft.put(None, BTreeMap::from([(0, number(99))]))?;
    let failure = draft.plan()?.apply().unwrap_err();
    let message = crate::editor::Problem::database_message(&failure);
    assert!(
        message.contains("SQLSTATE 428C9") && message.contains("id"),
        "{message}"
    );
    assert_eq!(failure.downcast_ref::<FailedChange>().unwrap().0, 1);
    assert_eq!(draft.change(0).unwrap().values[&0], "99");
    assert!(open(&src, "public", "qa_keyless")?.original.rows.is_empty());

    // The test role only has SELECT. Staging and reviewing still work.
    let mut restricted = open(&src, "public", "customers")?;
    restricted.put_cell(0, 1, text("denied"))?;
    let plan = restricted.plan()?;
    assert!(plan.preview().contains("UPDATE"));
    let failure = plan.apply().unwrap_err();
    let message = crate::editor::Problem::database_message(&failure);
    assert!(
        message.contains("SQLSTATE 42501") && message.contains("customers"),
        "{message}"
    );
    assert_eq!(restricted.change(0).unwrap().values[&1], "denied");
    assert_eq!(
        open(&src, "public", "customers")?.original.rows,
        restricted.original.rows
    );
    Ok(())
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

#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_json_postgres() -> Result<()> {
    documents(&lab::postgres()?, "public")
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_json_mysql() -> Result<()> {
    documents(&lab::network(Engine::Mysql)?, "dbhero_test")
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_json_maria() -> Result<()> {
    documents(&lab::network(Engine::Maria)?, "dbhero_test")
}
#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn server_transactions_json_mssql() -> Result<()> {
    documents(&lab::network(Engine::Ms)?, "dbo")
}

fn documents(src: &Source, schema: &str) -> Result<()> {
    let dialect = src.dialect();
    ensure!(
        dialect == Dialect::Sqlite
            || (std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
                && src.label() == "dbhero_test"),
        "Use the isolated driver test script"
    );
    let open = || open(src, schema, "qa_documents");
    let mut b = open()?;
    assert_eq!(
        b.target.fields[1].editor.json_root(),
        Some(if dialect == Dialect::Ms {
            JsonRoot::ObjectOrArray
        } else {
            JsonRoot::Any
        })
    );
    let field = &b.target.fields[1];
    assert!(field.parse("[1,]", dialect).is_err());
    let tree = crate::json::Tree::parse(&b.original.rows[0][1])
        .unwrap()
        .unwrap();
    let expr = tree.sql(3, "payload", dialect).unwrap();
    let script = format!(
        "SELECT {expr} AS result FROM {} WHERE id=1",
        b.target.qualified
    );
    let rows =
        crate::db::console::Session::default().execute(src, &script.into(), &Cancel::default())?;
    assert_eq!(rows[0].rows[0][0], "42");
    let json = r#"{"note":"Снег ' []","price":12.3,"data":[false,null]}"#;
    b.put_cell(0, 1, text(json))?;
    let has_enum = dialect.mysql() || dialect == Dialect::Pg;
    if has_enum {
        let state = &b.target.fields[2];
        let Editor::Enum(options) = &state.editor else {
            panic!("enum metadata missing")
        };
        assert_eq!(
            &**options,
            [
                "draft",
                "a,b",
                "it's",
                "",
                "NULL",
                "готов",
                r"C:\path",
                "line\nend"
            ]
        );
        assert!(state.parse("not listed", dialect).is_err());
        b.put_cell(0, 2, text("it's"))?;
    }
    if dialect == Dialect::Pg {
        assert_eq!(b.target.fields[3].editor, Editor::Json(JsonRoot::Any));
        assert_eq!(b.target.fields[4].editor, b.target.fields[2].editor);
        b.put_cell(0, 3, text(r#"{"k":1,"k":2}"#))?;
    }
    b.put(None, BTreeMap::from([(0, number(2)), (1, Cell::null())]))?;
    assert_eq!(b.plan()?.apply()?, 2);
    let mut reread = open()?;
    let first = &reread.original.rows[0];
    let value: serde_json::Value = serde_json::from_str(&first[1])?;
    assert_eq!(value["note"], "Снег ' []");
    assert_eq!(reread.original.rows[1][1].kind, Kind::Null);
    if has_enum {
        assert_eq!(first[2], "it's");
        assert_eq!(reread.original.rows[1][2], "draft");
    }
    if dialect == Dialect::Pg {
        assert_eq!(first[3], r#"{"k":1,"k":2}"#)
    }
    if dialect != Dialect::Ms {
        reread.put_cell(0, 1, text("null"))?;
        if has_enum {
            reread.put_cell(0, 2, text(""))?;
            reread.put_cell(1, 2, text(r"C:\path"))?;
        }
        reread.plan()?.apply()?;
        let result = open()?;
        assert_eq!(result.original.rows[0][1], "null");
        assert_ne!(result.original.rows[0][1].kind, Kind::Null);
        if has_enum {
            assert_eq!(result.original.rows[0][2], "");
            assert_eq!(result.original.rows[1][2], r"C:\path");
        }
    }
    Ok(())
}

fn transaction_scenarios(src: &Source, schema: &str) -> Result<()> {
    let open = || open(src, schema, "qa_edits");
    let mut b = open()?;
    assert_eq!(b.target.keys, [0, 1]);
    assert!(b.target.fields[5].generated);
    // Constraints are evaluated on commit, with the original driver error.
    let mut invalid = b.clone();
    invalid.put_cell(1, 2, Cell::null())?;
    let error = invalid.plan()?.apply().unwrap_err();
    assert!(
        format!("{error:#}").to_lowercase().contains("null"),
        "{error:#}"
    );
    assert!(invalid.change(1).is_some());
    assert_eq!(open()?.original.rows, b.original.rows);
    let mut change_key = b.clone();
    change_key.put_cell(0, 1, text("z"))?;
    change_key.plan()?.apply()?;
    let mut updated = open()?;
    let pos = updated
        .original
        .rows
        .iter()
        .position(|row| row[1] == "z")
        .unwrap();
    updated.put_cell(pos, 1, text("a"))?;
    updated.plan()?.apply()?;
    assert_eq!(open()?.original.rows, b.original.rows);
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
