use super::*;
use Dialect::{Maria, Ms, Mysql, Pg, Sqlite};

fn added(name: &str, ty: &str) -> Column {
    Column {
        name: name.into(),
        data_type: ty.into(),
        ..Default::default()
    }
}

fn index(name: &str, column: &str) -> Index {
    Index {
        name: name.into(),
        columns: vec![column.into()],
        ..Default::default()
    }
}

fn model(dialect: Dialect) -> Draft {
    let schema = if dialect == Sqlite {
        "main"
    } else {
        "workbench"
    };
    let mut snapshot = Snapshot::new(dialect, &TableId::new(schema, "orders"), true);
    snapshot.columns.push(Column {
        name: "qty".into(),
        data_type: "int".into(),
        can_drop: true,
        can_modify: dialect != Sqlite,
        can_default: dialect != Sqlite,
        can_rename: true,
        ..Default::default()
    });
    let original = snapshot.finish();
    Draft {
        name: original.id.name.clone(),
        columns: original.columns.clone(),
        original,
        ..Default::default()
    }
}

#[test]
fn sqlite_round_trip_includes_quoted_names_and_keeps_data() -> Result<()> {
    let source = Source::demo();
    source.sqlite_for_write()?.execute_batch(
        r#"CREATE TABLE "old""table"(id INTEGER PRIMARY KEY, label TEXT, obsolete INT) STRICT;
           CREATE INDEX old_idx ON "old""table"(obsolete);
           INSERT INTO "old""table" VALUES(1,'first',2);"#,
    )?;
    let id = TableId::new("main", "old\"table");
    let mut draft = Draft::load(&source, &id)?;
    assert!(!draft.changed());
    assert_eq!(draft.preview()?, Preview::default());
    assert!(draft.apply(&source).is_err());
    assert!(draft.columns[0].primary && draft.columns[0].not_null && !draft.columns[0].can_drop);
    assert_eq!(draft.types(), STRICT);
    draft.columns.pop();
    assert!(draft.preview().is_err(), "retained index lost silently");
    draft.indexes.clear();
    draft.name = "new\"table".into();
    draft.columns[1].name = "description\"; --".into();
    draft.columns.push(Column {
        default: "'O''Connor; --'".into(),
        not_null: true,
        ..added("author", "TEXT")
    });
    draft.indexes.push(Index {
        unique: true,
        ..index("ix\"quoted", "description\"; --")
    });
    let preview = draft.preview()?;
    assert_eq!(preview.changes, 6);
    assert!(preview.destructive);
    assert!(preview.warnings.iter().any(|w| w.contains("obsolete")));
    assert!(preview.sql.contains(
        r#"ALTER TABLE "main"."old""table" RENAME COLUMN "label" TO "description""; --";"#
    ));
    assert!(
        preview
            .sql
            .contains(r#"CREATE UNIQUE INDEX "main"."ix""quoted" ON "old""table""#)
    );
    assert!(draft.changed());
    draft.apply(&source)?;
    assert!(Draft::load(&source, &id).is_err());
    let after = Draft::load(&source, &TableId::new("main", &draft.name))?;
    assert_eq!(after.columns.len(), 3);
    assert_eq!(after.columns[1].name, draft.columns[1].name);
    assert_eq!(after.columns[2].default, "'O''Connor; --'");
    assert!(after.columns[2].not_null);
    assert_eq!(after.indexes[0].columns, [draft.columns[1].name.clone()]);
    let rows = source.query(r#"SELECT * FROM "new""table""#)?;
    assert_eq!(rows.rows[0][1], "first");
    assert_eq!(rows.rows[0][2], "O'Connor; --");
    Ok(())
}

#[test]
fn sqlite_protects_constraints_and_rejects_non_tables() -> Result<()> {
    let source = Source::demo();
    source.sqlite_for_write()?.execute_batch(
        "CREATE TABLE parent(a INT,b TEXT, total INT AS (a*2)) STRICT;
         CREATE UNIQUE INDEX uq ON parent(a);
         CREATE TABLE child(x INT REFERENCES parent(a));
         CREATE TABLE numbered(id INTEGER PRIMARY KEY AUTOINCREMENT);",
    )?;
    let load = |name| Draft::load(&source, &TableId::new("main", name));
    for name in ["sqlite_sequence", "top_customers", "missing"] {
        assert!(load(name).is_err());
    }
    assert!(Draft::load(&source, &TableId::new("temp", "customers")).is_err());
    let mut draft = load("parent")?;
    assert!(!draft.indexes[0].can_drop && !draft.columns[0].can_drop);
    assert!(!draft.columns[2].can_rename && !draft.columns[2].can_drop);
    assert!(!load("child")?.columns[0].can_drop);
    draft.indexes.clear();
    assert!(draft.preview().is_err());
    let customers = load("customers")?;
    assert!(!customers.columns[2].can_drop && !customers.columns[3].can_drop);
    assert!(customers.indexes.iter().any(|i| !i.can_drop && i.unique));
    let mut draft = load("parent")?;
    draft.columns[1].data_type = "BLOB".into();
    assert!(draft.preview().is_err());
    for (ty, value) in [
        ("VARCHAR(3)", "'x'"),
        ("INT", ""),
        ("INT", "NULL"),
        ("TEXT", "CURRENT_TIMESTAMP"),
    ] {
        let mut draft = load("parent")?;
        draft.columns.push(Column {
            not_null: true,
            default: value.into(),
            ..added("required", ty)
        });
        assert!(draft.preview().is_err());
    }
    Ok(())
}

#[test]
fn sqlite_rechecks_after_lock_and_rolls_back_late_failure() -> Result<()> {
    let source = Source::demo();
    let id = TableId::new("main", "customers");
    let mut draft = Draft::load(&source, &id)?;
    draft.columns.push(added("nickname", "TEXT"));
    assert!(draft.apply(&Source::demo()).is_err());
    let mut bad = draft.clone();
    bad.original.id.name = "orders".into();
    assert!(bad.apply(&source).is_err());
    let mut conflict = draft.clone();
    conflict
        .indexes
        .push(index("idx_orders_customer", "nickname"));
    conflict.preview()?;
    assert!(conflict.apply(&source).is_err());
    assert_eq!(Draft::load(&source, &id)?.original, draft.original);

    let mut other = draft.clone();
    other.columns.last_mut().unwrap().name = "first_change".into();
    other.apply(&source)?;
    assert!(draft.apply(&source).is_err());
    let current = Draft::load(&source, &id)?;
    assert_eq!(current.columns.last().unwrap().name, "first_change");
    assert!(!current.columns.iter().any(|c| c.name == "nickname"));
    Ok(())
}

#[test]
fn sqlite_file_rename_updates_foreign_keys_and_never_recreates_a_missing_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.sqlite");
    create::new_file(&path)?;
    let source = Source::File(path.clone());
    source.sqlite_for_write()?.execute_batch(
        "CREATE TABLE owner(id INTEGER PRIMARY KEY, label TEXT);
         CREATE TABLE child(owner_id INTEGER REFERENCES owner(ID));
         INSERT INTO owner VALUES(1,'label');
         INSERT INTO child VALUES(1);",
    )?;
    let mut draft = Draft::load(&source, &TableId::new("main", "owner"))?;
    draft.name = "renamed".into();
    draft.columns[0].name = "pk".into();
    draft.apply(&source)?;
    let db = source.sqlite()?;
    let parent: String = db.query_row(
        r#"SELECT "table"||'.'||"to" FROM pragma_foreign_key_list('child')"#,
        [],
        |r| r.get(0),
    )?;
    assert_eq!(parent, "renamed.pk");
    drop(db);
    let mut next = Draft::load(&source, &TableId::new("main", "renamed"))?;
    next.columns.push(added("data", "TEXT"));
    std::fs::remove_file(&path)?;
    assert!(next.apply(&source).is_err());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn a_partial_index_requires_an_explicit_drop_even_for_a_predicate_only_column() -> Result<()> {
    let mut draft = model(Pg);
    let mut index = index("partial", "other");
    index.can_drop = true;
    index.original = Some(0);
    draft.original.indexes.push(index.clone());
    draft
        .original
        .index_dependencies
        .insert("partial".into(), vec!["qty".into()]);
    draft.indexes.push(index);
    let mut other = added("other", "int");
    other.original = Some(1);
    draft.original.columns.push(other.clone());
    draft.columns = vec![other];
    assert!(draft.preview().is_err());
    draft.indexes.clear();
    let sql = draft.preview()?.sql;
    assert!(sql.starts_with(r#"DROP INDEX "workbench"."partial";"#));
    assert!(sql.ends_with(r#"DROP COLUMN "qty";"#));
    Ok(())
}

#[test]
fn dialects_use_transactional_commands_or_one_combined_alter() -> Result<()> {
    for d in [Pg, Ms, Mysql, Maria] {
        let mut draft = model(d);
        draft.name = "details".into();
        draft.columns[0].name = "units".into();
        draft.columns[0].data_type = "bigint".into();
        draft.columns[0].not_null = true;
        draft.columns[0].default = "4".into();
        draft.columns.push(added("buyer", "varchar(80)"));
        draft.indexes.push(index("buyers", "buyer"));
        let p = draft.preview()?;
        assert_eq!(p.changes, 4);
        assert!(p.destructive && !p.warnings.is_empty());
        if d.mysql() {
            assert_eq!(sql::render(&draft)?.commands().len(), 1);
            assert_eq!(p.sql.matches("ALTER TABLE").count(), 1);
            assert!(
                p.sql
                    .contains("CHANGE COLUMN `qty` `units` BIGINT NOT NULL DEFAULT 4")
            );
            assert!(p.sql.contains("ADD INDEX `buyers` (`buyer`)"));
            assert!(p.sql.ends_with("RENAME TO `workbench`.`details`;"));
            assert!(p.warnings.iter().any(|s| s.contains("ALTER TABLE")));
        } else if d == Ms {
            assert!(p.sql.contains("ALTER COLUMN [qty] BIGINT NOT NULL;"));
            assert!(p.sql.contains("ADD DEFAULT 4 FOR [qty];"));
            assert!(p.sql.contains(
                "EXEC sys.sp_rename N'[workbench].[orders].[qty]', N'units', N'COLUMN';"
            ));
            assert!(
                p.sql
                    .contains("CREATE INDEX [buyers] ON [workbench].[orders] ([buyer]);")
            );
        } else {
            assert!(
                p.sql.contains(
                    r#"ALTER TABLE "workbench"."orders" ALTER COLUMN "qty" TYPE bigint;"#
                )
            );
            assert!(p.sql.contains(r#"ALTER COLUMN "qty" SET DEFAULT 4;"#));
            assert!(p.sql.contains(r#"ALTER COLUMN "qty" SET NOT NULL;"#));
            assert!(p.sql.ends_with(r#"RENAME TO "details";"#));
        }
    }
    Ok(())
}

#[test]
fn catalog_text_is_not_executable_and_sql_server_defaults_are_named() -> Result<()> {
    let mut draft = model(Ms);
    draft
        .original
        .defaults
        .insert("qty".into(), "df]'quoted".into());
    draft.original.columns[0].default = "((1)); DROP TABLE t".into();
    draft.columns[0].default = "'O''Connor'".into();
    draft.columns[0].name = "qty' ; DROP TABLE t; --".into();
    let sql = draft.preview()?.sql;
    assert!(sql.contains("DROP CONSTRAINT [df]]'quoted];"));
    assert!(sql.contains("ADD DEFAULT N'O''Connor' FOR [qty];"));
    assert!(sql.contains("N'qty'' ; DROP TABLE t; --', N'COLUMN'"));
    assert!(!sql.contains("((1))"));
    for d in [Mysql, Maria] {
        let mut draft = model(d);
        draft.original.columns[0].default = "1, DROP COLUMN vulnerable".into();
        draft.columns[0] = draft.original.columns[0].clone();
        draft.columns[0].not_null = true;
        assert!(draft.preview().is_err());
    }
    Ok(())
}

#[test]
fn accepted_types_and_defaults_cannot_extend_the_diff() -> Result<()> {
    for d in [Pg, Sqlite, Ms, Mysql, Maria] {
        for ty in types(d) {
            let mut draft = model(d);
            draft.columns.push(added("new", ty));
            draft.preview().unwrap_or_else(|e| panic!("{d:?} {ty} {e}"));
        }
        for ty in [
            "int; DROP TABLE users",
            "int, DROP COLUMN qty",
            "int DEFAULT 1",
            "varchar(10) /*a*/",
            "int EXEC sp_who",
            "int /*!80000 NOT NULL */",
        ] {
            let mut draft = model(d);
            draft.columns.push(added("new", ty));
            assert!(draft.preview().is_err(), "{d:?} {ty}");
        }
        for default in [
            "1;COMMIT",
            "1, DROP COLUMN qty",
            "'x' --",
            "1 /*x*/",
            "1 EXEC sp_who",
            "CURRENT_TIMESTAMP()",
            "pg_sleep(2)",
            "''''x'",
            "'\0'",
        ] {
            let mut draft = model(d);
            draft.columns.push(Column {
                default: default.to_owned(),
                ..added("new", "int")
            });
            assert!(draft.preview().is_err(), "{d:?} {default}");
        }
        for default in ["'O''Connor'", "NULL", "TRUE", "FALSE", "-3.120"] {
            literal(d, default)?;
        }
        if d.mysql() {
            assert!(literal(d, "'\\'").is_err());
        }
    }
    Ok(())
}

#[test]
fn invalid_originals_locked_fields_and_duplicate_names_fail_closed() {
    for d in [Pg, Sqlite, Ms, Mysql, Maria] {
        let mut draft = model(d);
        draft.columns.clear();
        assert!(draft.preview().is_err());
        let mut draft = model(d);
        draft.columns[0].original = Some(usize::MAX);
        assert!(draft.preview().is_err());
        let mut draft = model(d);
        draft.columns[0].primary = true;
        assert!(draft.preview().is_err());
        let mut draft = model(d);
        draft.columns.push(added("qty", "int"));
        assert!(draft.preview().is_err());
        let mut draft = model(d);
        draft.indexes.push(index("missing", "nonexistent"));
        assert!(draft.preview().is_err());
        draft.indexes[0].columns = vec!["qty".into(), "qty".into()];
        assert!(draft.preview().is_err());
        let mut draft = model(d);
        draft.original.can_alter = false;
        draft.name = "renamed".into();
        assert!(draft.preview().is_err());
    }
}

fn pk_draft(dialect: Dialect, name: &str, columns: &[&str]) -> Draft {
    let schema = if dialect == Sqlite {
        "main"
    } else {
        "workbench"
    };
    let mut snapshot = Snapshot::new(dialect, &TableId::new(schema, "orders"), true);
    snapshot.can_primary = dialect != Sqlite;
    snapshot.columns = vec![
        Column {
            name: "id".into(),
            data_type: "int".into(),
            not_null: true,
            primary: true,
            can_rename: true,
            can_drop: true,
            can_modify: dialect != Sqlite,
            can_default: dialect != Sqlite,
            ..Default::default()
        },
        Column {
            name: "code".into(),
            data_type: if dialect == Ms {
                "nvarchar(20)".into()
            } else if dialect == Sqlite {
                "TEXT".into()
            } else {
                "text".into()
            },
            can_rename: true,
            can_drop: true,
            can_modify: dialect != Sqlite,
            can_default: dialect != Sqlite,
            ..Default::default()
        },
    ];
    snapshot.primary_key = Some((
        name.into(),
        columns.iter().map(|c| (*c).to_owned()).collect(),
    ));
    let original = snapshot.finish();
    Draft {
        name: original.id.name.clone(),
        columns: original.columns.clone(),
        original,
        ..Default::default()
    }
}

#[test]
fn primary_key_changes_are_table_constraints_per_dialect() -> Result<()> {
    let mut pg = pk_draft(Pg, "orders_pkey", &["id"]);
    pg.columns[1].primary = true;
    let preview = pg.preview()?;
    assert_eq!(preview.changes, 2);
    assert!(
        preview
            .sql
            .contains(r#"ALTER TABLE "workbench"."orders" DROP CONSTRAINT "orders_pkey";"#)
    );
    assert!(
        preview
            .sql
            .contains(r#"ALTER TABLE "workbench"."orders" ADD PRIMARY KEY ("id", "code");"#)
    );

    let mut my = pk_draft(Mysql, "PRIMARY", &["id"]);
    my.columns[1].primary = true;
    let preview = my.preview()?;
    assert_eq!(preview.changes, 2);
    assert!(preview.sql.contains("DROP PRIMARY KEY"));
    assert!(preview.sql.contains("ADD PRIMARY KEY (`id`, `code`)"));
    assert!(preview.sql.starts_with("ALTER TABLE `workbench`.`orders`"));

    let mut ms = pk_draft(Ms, "PK_orders", &["id"]);
    ms.columns[1].primary = true;
    let preview = ms.preview()?;
    assert_eq!(preview.changes, 2);
    assert!(
        preview
            .sql
            .contains("ALTER TABLE [workbench].[orders] DROP CONSTRAINT [PK_orders];")
    );
    assert!(
        preview.sql.contains(
            "ALTER TABLE [workbench].[orders] ALTER COLUMN [code] NVARCHAR(20) NOT NULL;"
        ),
        "{}",
        preview.sql
    );
    assert!(
        preview
            .sql
            .contains("ALTER TABLE [workbench].[orders] ADD PRIMARY KEY ([id], [code]);")
    );
    Ok(())
}

#[test]
fn dropping_and_removing_a_primary_key_column_is_allowed_only_when_supported() -> Result<()> {
    let mut pg = pk_draft(Pg, "orders_pkey", &["id"]);
    pg.columns.remove(0);
    let preview = pg.preview()?;
    assert!(preview.destructive);
    assert!(
        preview
            .sql
            .contains(r#"ALTER TABLE "workbench"."orders" DROP CONSTRAINT "orders_pkey";"#)
    );
    assert!(
        preview
            .sql
            .contains(r#"ALTER TABLE "workbench"."orders" DROP COLUMN "id";"#)
    );

    let mut sqlite = pk_draft(Sqlite, "", &["id"]);
    sqlite.columns[1].primary = true;
    assert!(sqlite.preview().is_err());

    let mut unchanged = pk_draft(Pg, "orders_pkey", &["id"]);
    assert!(!unchanged.changed());
    unchanged.columns[0].not_null = true;
    assert!(unchanged.preview()?.sql.is_empty());
    Ok(())
}
