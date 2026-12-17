use super::*;
use crate::db::create::{Check, Grant};
use rusqlite::Connection;

fn col(name: &str, typ: &str) -> Column {
    Column {
        name: name.into(),
        data_type: typ.into(),
        ..Default::default()
    }
}

fn quick(d: Dialect) -> Design {
    let (schema, ty, id) = match d {
        Sqlite => ("main", "INTEGER", "AUTOINCREMENT"),
        Ms => ("dbo", "bigint", "IDENTITY"),
        _ => ("shop", "BIGINT UNSIGNED", "AUTO_INCREMENT"),
    };
    Design {
        schema: schema.into(),
        name: "items".into(),
        dialect: d,
        columns: vec![Column {
            identity: id.into(),
            not_null: true,
            ..col("id", ty)
        }],
        keys: vec![Key {
            primary: true,
            columns: vec!["id".into()],
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn sqlite_execute(db: &Connection, d: &Design) -> Result<()> {
    for s in statements(d)? {
        db.execute(&s, [])?;
    }
    Ok(())
}

#[test]
fn sqlite_identity_preserves_constraint_and_partial_index() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let mut d = quick(Sqlite);
    d.strict = true;
    d.keys[0].name = "pk_order".into();
    d.columns.push(Column {
        default: "'о''к'".into(),
        not_null: true,
        ..col("title", "TEXT")
    });
    d.columns.push(Column {
        generated: "length(title)".into(),
        ..col("letters", "integer")
    });
    d.checks.push(Check {
        name: "title_ok".into(),
        expression: "length(title) > 0".into(),
    });
    d.indexes.push(Index {
        unique: true,
        columns: vec!["title".into()],
        predicate: "letters > 0".into(),
        ..Default::default()
    });
    let sql = d.sql()?;
    assert_eq!(sql.matches("PRIMARY KEY").count(), 1);
    assert!(sql.contains("INTEGER CONSTRAINT \"pk_order\" PRIMARY KEY AUTOINCREMENT"));
    assert!(sql.contains("INDEX \"main\".\"ix_items_1\" ON \"items\""));
    sqlite_execute(&db, &d)?;
    db.execute("INSERT INTO items DEFAULT VALUES", [])?;
    assert_eq!(
        db.query_row("SELECT id, title, letters FROM items", [], |r| Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?
        )))?,
        (1, "о'к".into(), 3)
    );
    assert!(db.execute("INSERT INTO items DEFAULT VALUES", []).is_err());
    assert!(
        db.execute("INSERT INTO items (title) VALUES ('')", [])
            .is_err()
    );
    db.execute("DELETE FROM items", [])?;
    db.execute("INSERT INTO items DEFAULT VALUES", [])?;
    assert_eq!(db.last_insert_rowid(), 2);
    Ok(())
}

#[test]
fn sqlite_compound_keys_and_deferred_references() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON; CREATE TABLE parents (n integer, code text, PRIMARY KEY(n,code));",
    )?;
    let mut d = quick(Sqlite);
    d.strict = true;
    d.without_rowid = true;
    d.columns[0].identity.clear();
    d.columns.push(col("tag", "text"));
    d.keys[0].columns.push("tag".into());
    d.foreign_keys.push(ForeignKey {
        name: "fk_parent".into(),
        columns: vec!["id".into(), "tag".into()],
        ref_table: "parents".into(),
        ref_schema: "main".into(),
        ref_columns: vec!["n".into(), "code".into()],
        on_delete: "cascade".into(),
        on_update: "restrict".into(),
        deferrable: true,
        initially_deferred: true,
    });
    let sql = d.sql()?;
    assert!(sql.contains("REFERENCES \"parents\" (\"n\", \"code\")"));
    assert!(sql.ends_with(" STRICT, WITHOUT ROWID;"));
    sqlite_execute(&db, &d)?;
    db.execute_batch(
        "BEGIN; INSERT INTO items VALUES(1,'x'); INSERT INTO parents VALUES(1,'x'); COMMIT;",
    )?;
    assert!(db.execute("INSERT INTO items VALUES(2,'z')", []).is_err());
    db.execute("DELETE FROM parents", [])?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM items", [], |r| r.get::<_, i64>(0))?,
        0
    );
    d.foreign_keys[0].ref_schema = "temp".into();
    assert!(d.sql().is_err());
    Ok(())
}

#[test]
fn quoted_names_and_literals_never_add_sqlite_commands() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let mut d = quick(Sqlite);
    d.name = "table\"; DROP TABLE keep;--".into();
    let extra = "type\"; DROP TABLE keep;--";
    d.columns.push(Column {
        default: "'a''; DROP TABLE keep;--'".into(),
        ..col(extra, "TEXT")
    });
    d.indexes.push(Index {
        columns: vec![extra.into()],
        ..Default::default()
    });
    db.execute("CREATE TABLE keep(x)", [])?;
    db.execute_batch(&d.sql()?)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM keep", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name=?1",
            [&d.name],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}

#[test]
fn sql_server_computed_column_and_filtered_covering_index() -> Result<()> {
    let mut d = quick(Ms);
    d.schema = "app]one".into();
    d.columns.extend([
        col("qty", "int"),
        col("price", "decimal(18,2)"),
        Column {
            generated: "[qty] * [price]".into(),
            ..col("total", "")
        },
        Column {
            default: "N'Вход''; --'".into(),
            ..col("name", "nvarchar(max)")
        },
    ]);
    d.indexes.push(Index {
        columns: vec!["price".into()],
        include: vec!["qty".into(), "name".into()],
        predicate: "[price] IS NOT NULL".into(),
        ..Default::default()
    });
    d.foreign_keys.push(ForeignKey {
        columns: vec!["qty".into()],
        ref_table: "other".into(),
        on_delete: "set default".into(),
        ..Default::default()
    });
    let sql = statements(&d)?;
    assert_eq!(sql.len(), 2);
    assert!(sql[0].contains("CREATE TABLE [app]]one].[items]"));
    assert!(sql[0].contains("[id] BIGINT IDENTITY(1,1) NOT NULL"));
    assert!(sql[0].contains("[total] AS ([qty] * [price]) PERSISTED"));
    assert!(sql[0].contains("DEFAULT (N'Вход''; --')"));
    assert!(sql[0].contains("REFERENCES [app]]one].[other] ON DELETE SET DEFAULT"));
    assert_eq!(
        sql[1],
        "CREATE INDEX [ix_items_1] ON [app]]one].[items] ([price]) INCLUDE ([qty], [name]) WHERE ([price] IS NOT NULL);"
    );
    d.foreign_keys[0].on_delete = "RESTRICT".into();
    assert!(d.sql().is_err());
    Ok(())
}

#[test]
fn innodb_has_one_statement_even_with_comments_and_indexes() -> Result<()> {
    for dialect in [Mysql, Maria] {
        let mut d = quick(dialect);
        d.name = "user`events".into();
        d.comment = "It's a test; ok".into();
        d.columns.extend([
            Column {
                comment: "User's note".into(),
                default: "'not set'".into(),
                ..col("name", "varchar(120)")
            },
            Column {
                generated: "lower(`name`)".into(),
                ..col("norm", "varchar(120)")
            },
            Column {
                default: "CURRENT_TIMESTAMP".into(),
                ..col("created", "timestamp")
            },
        ]);
        d.indexes.push(Index {
            unique: true,
            columns: vec!["name".into(), "created".into()],
            ..Default::default()
        });
        d.keys.push(Key {
            name: "uq".into(),
            columns: vec!["norm".into()],
            ..Default::default()
        });
        d.checks.push(Check {
            expression: "length(name) > 0".into(),
            ..Default::default()
        });
        d.foreign_keys.push(ForeignKey {
            columns: vec!["name".into()],
            ref_schema: "public".into(),
            ref_table: "people".into(),
            ref_columns: vec!["name".into()],
            on_update: "cascade".into(),
            ..Default::default()
        });
        let sql = statements(&d)?;
        assert_eq!(sql.len(), 1);
        let s = &sql[0];
        assert!(s.contains("CREATE TABLE `shop`.`user``events`"));
        assert!(s.contains("`id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT"));
        assert!(s.contains("COMMENT 'User''s note'"));
        assert!(s.contains("GENERATED ALWAYS AS (lower(`name`)) STORED"));
        assert!(s.contains("REFERENCES `public`.`people` (`name`) ON UPDATE CASCADE"));
        assert!(s.contains("UNIQUE INDEX `ix_user``events_1` (`name`, `created`)"));
        assert!(s.ends_with(" ENGINE=InnoDB COMMENT='It''s a test; ok';"));
        d.foreign_keys[0].ref_columns.clear();
        assert!(d.sql().is_err());
    }
    Ok(())
}

#[test]
fn unsupported_features_are_explicit_errors() {
    for dialect in [Sqlite, Ms, Mysql, Maria] {
        let d = quick(dialect);
        let mut altered = d.clone();
        altered.grants.push(Grant::default());
        assert!(altered.sql().is_err());
        let mut altered = d.clone();
        altered.keys[0].deferrable = true;
        assert!(altered.sql().is_err());
        let mut altered = d.clone();
        altered.columns.push(Column {
            identity: d.columns[0].identity.clone(),
            ..col("x", "INT")
        });
        assert!(altered.sql().is_err());
        let mut altered = d.clone();
        altered.without_rowid = true;
        assert!(altered.sql().is_err());
        if dialect != Sqlite {
            let mut altered = d.clone();
            altered.strict = true;
            assert!(altered.sql().is_err());
        }
        let mut altered = d.clone();
        altered.comment = if dialect.mysql() {
            "\\unsafe".into()
        } else {
            "note".into()
        };
        assert!(altered.sql().is_err());
        if dialect.mysql() {
            let mut altered = d.clone();
            altered.indexes.push(Index {
                columns: vec!["id".into()],
                predicate: "id>0".into(),
                ..Default::default()
            });
            assert!(altered.sql().is_err());
        }
    }
}

#[test]
fn portable_types_and_expressions_are_isolated() {
    for dialect in [Sqlite, Ms, Mysql, Maria] {
        let d = quick(dialect);
        for bad in [
            "int NOT NULL",
            "int, admin BIT",
            "text); COMMIT; --",
            "decimal(8,0) CHECK(false)",
            "int /* ok */",
            "int\0blob",
            "varchar(100, 1) DEFAULT 1",
        ] {
            assert!(
                types::column_type(&d, bad, false).is_err(),
                "{dialect:?}: {bad}"
            );
        }
        for bad in [
            "1;SELECT 1",
            "1), x int, CHECK (1",
            "0 /* x */",
            "1-- ok",
            "?",
            "(select 1)",
            "a IN (SELECT 1)",
            "a, b",
            "x + (SELECT 1)",
            "CASE WHEN 1 THEN f() END",
            "sleep(1)",
            "@v",
            "1\nGO\nCREATE TABLE other(x int)",
        ] {
            assert!(
                expr::expression(dialect, bad).is_err(),
                "{dialect:?}: {bad}"
            );
        }
        for good in [
            "1",
            "42.01",
            "price * qty",
            "CURRENT_TIMESTAMP",
            "LOWER(name)",
            "CASE WHEN title IS NULL THEN 0 ELSE 1 END",
            "x BETWEEN 1 AND 10",
            "x IN (1, 2, 3)",
            "name <> 'it''s fine'",
        ] {
            assert!(
                expr::expression(dialect, good).is_ok(),
                "{dialect:?}: {good}"
            );
        }
    }
    for dialect in [Mysql, Maria] {
        for bad in [
            "1 # extra",
            "0/*!50000 VALUE */",
            "1 /*!50500 + 2 */",
            "/*!50000 1 */",
            "1 /*M!100300 VALUE */",
            "\"string\"",
            "'a\\' OR 1 = 1 -- '",
            "1 || 2",
        ] {
            assert!(expr::expression(dialect, bad).is_err(), "{bad}");
        }
        assert_eq!(
            expr::expression(dialect, "'/*!50000 1 */'").unwrap(),
            "'/*!50000 1 */'"
        );
        let d = quick(dialect);
        for ty in [
            "int unsigned",
            "bigint unsigned",
            "varchar(255)",
            "decimal(18,2)",
            "binary(16)",
            "varbinary(255)",
            "datetime(6)",
            "enum('x','a''b')",
        ] {
            assert!(types::column_type(&d, ty, false).is_ok(), "{ty}");
        }
        for bad in [
            "enum",
            "set",
            "enum(",
            "enum()",
            "enum('x', foo)",
            "enum('x' /*!50100 , 'y' */)",
            "set('x\\'')",
            "enum('x') CHECK (1)",
            "varchar(1) unsigned",
        ] {
            assert!(types::column_type(&d, bad, false).is_err(), "{bad}");
        }
    }
}
