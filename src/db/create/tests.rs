use super::*;
use crate::db::{lab, quote};

fn col(name: &str, ty: &str) -> Column {
    Column {
        name: name.into(),
        data_type: ty.into(),
        ..Default::default()
    }
}

fn design() -> Design {
    Design {
        schema: "workbench".into(),
        name: "events".into(),
        columns: vec![
            Column {
                identity: "always".into(),
                ..col("id", "bigint")
            },
            Column {
                not_null: true,
                default: "'open'".into(),
                comment: "name's state".into(),
                ..col("status", "text")
            },
            Column {
                generated: "lower(status)".into(),
                ..col("normalized", "text")
            },
            col("parent", "bigint"),
            Column {
                default: "CURRENT_TIMESTAMP".into(),
                ..col("created", "timestamp(3) with time zone")
            },
        ],
        keys: vec![Key {
            primary: true,
            columns: vec!["id".into()],
            ..Default::default()
        }],
        foreign_keys: vec![ForeignKey {
            columns: vec!["parent".into()],
            ref_table: "events".into(),
            ref_columns: vec!["id".into()],
            on_delete: "set null".into(),
            deferrable: true,
            initially_deferred: true,
            ..Default::default()
        }],
        checks: vec![Check {
            name: "status_ck".into(),
            expression: "status IN ('open', 'closed')".into(),
        }],
        indexes: vec![Index {
            columns: vec!["status".into()],
            include: vec!["id".into()],
            method: "btree".into(),
            predicate: "status <> 'closed'".into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn preview_matches_order_of_operations() -> Result<()> {
    let mut d = design();
    d.comment = "It's a test \\\\ true".into();
    d.grants = vec![Grant {
        role: "team\"QA".into(),
        privileges: vec!["select".into(), "insert".into()],
        grant_option: true,
    }];
    d.owner = "new owner".into();
    d.unlogged = true;
    d.storage = "fillfactor=75, toast.autovacuum_enabled=false".into();
    d.access_method = "heap".into();
    d.tablespace = "fast".into();
    let sql = d.sql()?;
    assert_eq!(sql, d.statements()?.join("\n\n"));
    assert!(sql.starts_with("CREATE UNLOGGED TABLE \"workbench\".\"events\" ("));
    for part in [
        "\"id\" bigint GENERATED ALWAYS AS IDENTITY",
        "\"status\" text DEFAULT ('open') NOT NULL",
        "GENERATED ALWAYS AS (lower(status)) STORED",
        "PRIMARY KEY (\"id\")",
        "FOREIGN KEY (\"parent\") REFERENCES \"workbench\".\"events\" (\"id\") ON DELETE SET NULL DEFERRABLE INITIALLY DEFERRED",
        "CONSTRAINT \"status_ck\" CHECK (status IN ('open', 'closed'))",
        "USING \"heap\"\nWITH (fillfactor = 75, toast.autovacuum_enabled = false)\nTABLESPACE \"fast\";",
        "IS E'It''s a test \\\\\\\\ true';",
        "IS E'name''s state';",
        "USING \"btree\" (\"status\") INCLUDE (\"id\") WHERE (status <> 'closed');",
        "GRANT SELECT, INSERT ON TABLE \"workbench\".\"events\" TO \"team\"\"QA\" WITH GRANT OPTION;",
    ] {
        assert!(sql.contains(part), "{part} missing in {sql}");
    }
    assert!(sql.ends_with("OWNER TO \"new owner\";"));
    Ok(())
}

#[test]
fn arbitrary_identifiers_stay_quoted_and_control_characters_are_rejected() -> Result<()> {
    let mut d = design();
    d.name = "table\"; SELECT 1; --".into();
    d.schema = "one.two".into();
    d.columns[4].name = "year \"end\"".into();
    d.owner = "root; GRANT ALL".into();
    assert!(d.sql()?.contains("\"one.two\".\"table\"\"; SELECT 1; --\""));
    assert!(d.sql()?.contains("\"year \"\"end\"\"\""));
    assert!(d.sql()?.ends_with("OWNER TO \"root; GRANT ALL\";"));
    d.name = "ю".repeat(32);
    assert!(d.sql().is_err());
    d.name = "with a\nline".into();
    assert!(d.sql().is_err());
    d.name = "ok".into();
    d.comment = "null\0byte".into();
    assert!(d.sql().is_err());
    Ok(())
}

#[test]
fn valid_postgres_values_and_types() {
    for ty in [
        "integer",
        "bigserial",
        "numeric(9,2)",
        "varchar(48)[]",
        "character varying(50)",
        "double precision",
        "timestamptz",
        "timestamp(3) without time zone",
        "time with time zone",
        "public.status",
        "\"Données\".\"a\"\"b\"[]",
        "uuid",
        "jsonb",
        "int4[][]",
    ] {
        assert_eq!(
            fragments::data_type(ty).unwrap_or_else(|e| panic!("{ty} {e}")),
            ty
        );
    }
    for expr in [
        "now()",
        "CURRENT_DATE",
        "CURRENT_TIMESTAMP",
        "pg_catalog.gen_random_uuid()",
        "price * quantity",
        "EXTRACT(YEAR FROM created)",
        "lower(name) LIKE 'a%'",
        "CASE WHEN id IS NULL THEN 0 ELSE id + 1 END",
        "length(trim(name)) BETWEEN 1 AND 20",
        "coalesce((payload->>'score')::numeric, 0) >= 1.0",
        "ARRAY[1, 2]",
        "'{}'::jsonb",
        "'a; -- b /* literal */'",
        "'don''t split'",
        "x IS NOT NULL AND y IN (0, 1)",
    ] {
        assert_eq!(
            fragments::expression(expr).unwrap_or_else(|e| panic!("{expr} {e}")),
            expr
        );
    }
}

#[test]
fn type_and_expression_are_one_fragment() {
    for ty in [
        "",
        "int DEFAULT 1",
        "text NOT NULL",
        "int, extra text",
        "int CONSTRAINT x UNIQUE",
        "text); SELECT 1; --",
        "int /* note */",
        "varchar(2))",
        "text --",
        "text\0abc",
        "int REFERENCES t",
    ] {
        assert!(fragments::data_type(ty).is_err(), "{ty}");
    }
    for expr in [
        "",
        "0 CHECK(false)",
        "1), x int, CHECK (1",
        "x, id",
        "(SELECT 1)",
        "EXISTS (SELECT 1)",
        "pg_sleep(1)",
        "1; SELECT 1",
        "'x' --",
        "'x'/*",
        "'x' /* ok */",
        "$1",
        "$$body$$",
        "a IN (SELECT 1)",
        "((1)",
        "1 >= 0) OR true OR (a > 0",
        "lower((SELECT 'x'))",
        "CASE WHEN true THEN f() END",
        "public.now()",
    ] {
        assert!(fragments::expression(expr).is_err(), "{expr}");
    }
    let deep = format!("{}1{}", "(".repeat(200), ")".repeat(200));
    assert!(fragments::expression(&deep).is_err());
}

#[test]
fn validation_rejects_bad_options_and_dangling_references() {
    for break_it in [
        (|d: &mut Design| d.columns.clear()) as fn(&mut Design),
        |d| d.keys.push(d.keys[0].clone()),
        |d| d.keys[0].columns.clear(),
        |d| d.keys[0].columns.push("id".into()),
        |d| d.keys[0].columns.push("unknown".into()),
        |d| d.columns[0].default = "1".into(),
        |d| d.columns[1].name = "id".into(),
        |d| d.foreign_keys[0].on_update = "CASCADE; COMMIT".into(),
        |d| d.foreign_keys[0].ref_columns.push("status".into()),
        |d| d.foreign_keys[0].deferrable = false,
        |d| d.indexes[0].include.push("status".into()),
        |d| d.indexes[0].predicate = "true; SELECT 1".into(),
        |d| {
            d.grants.push(Grant {
                role: "PUBLIC".into(),
                privileges: vec!["SELECT".into()],
                grant_option: true,
            })
        },
        |d| {
            d.grants.push(Grant {
                role: "a".into(),
                privileges: vec!["ALL".into(), "SELECT".into()],
                ..Default::default()
            })
        },
        |d| {
            d.grants.push(Grant {
                role: "a".into(),
                privileges: vec!["ALL; COMMIT".into()],
                ..Default::default()
            })
        },
        |d| d.storage = "fillfactor=85); SELECT 1; --".into(),
        |d| d.partition_by = "RANGE".into(),
        |d| d.partition_key = "id".into(),
    ] {
        let mut d = design();
        break_it(&mut d);
        assert!(d.sql().is_err(), "{d:?}");
    }
}

#[test]
fn partition_keys_and_compound_constraints() -> Result<()> {
    let mut d = design();
    d.partition_by = "HASH".into();
    d.partition_key = "id, status".into();
    assert!(d.sql().is_err());
    d.keys[0].columns.push("status".into());
    d.foreign_keys[0].columns.push("status".into());
    d.foreign_keys[0].ref_columns.push("status".into());
    assert!(d.sql()?.contains("PARTITION BY HASH (\"id\", \"status\")"));
    d.partition_by = "LIST".into();
    assert!(d.sql().is_err());
    d.partition_key = "lower(status)".into();
    assert!(d.sql().is_err());
    d.keys.clear();
    d.foreign_keys.clear();
    assert!(d.sql()?.contains("PARTITION BY LIST ((lower(status)))"));
    d.partition_key = "normalized".into();
    assert!(d.sql().is_err());
    Ok(())
}

/// A name chosen here cannot collide with a user's draft or the row-editor
/// fixture. Nothing outside the disposable workbench schema is changed.
#[test]
#[ignore = "Requires disposable PostgreSQL from dev/test-drivers.sh"]
fn create_table_postgres() -> Result<()> {
    let source = lab::postgres()?;
    ensure!(
        std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
            && source.label() == "dbhero_test",
        "Use the isolated driver test script"
    );
    let options = Options::load(&source, "workbench")?;
    assert!(options.can_create);
    assert!(!Options::load(&source, "pg_catalog")?.can_create);
    for expected in ["integer", "text", "uuid", "timestamp with time zone"] {
        assert!(options.types.iter().any(|t| t == expected), "{expected}");
    }
    assert!(options.roles.iter().any(|r| r == "dbhero"));
    assert!(options.access_methods.iter().any(|m| m == "heap"));
    assert!(options.index_methods.iter().any(|m| m == "btree"));

    let mut d = design();
    d.name = format!("qa_ddl_{}", uuid::Uuid::new_v4().simple());
    d.foreign_keys[0].ref_table = d.name.clone();
    d.unlogged = true;
    d.storage = "fillfactor=75".into();
    d.access_method = "heap".into();
    d.comment = "It's a test \\ с текстом".into();
    d.owner = "dbhero".into();
    let path = format!("workbench.{}", quote(&d.name));
    let mut conn = pg::connect(&source)?;
    let exists = |conn: &mut postgres::Client| -> Result<bool> {
        Ok(conn
            .query_one("SELECT pg_catalog.to_regclass($1) IS NOT NULL", &[&path])?
            .try_get(0)?)
    };
    assert!(!exists(&mut conn)?);
    let mut failed = d.clone();
    failed.indexes[0].method = "ddl_method_does_not_exist".into();
    assert!(failed.apply(&source).is_err());
    assert!(
        !exists(&mut conn)?,
        "an error in CREATE INDEX must roll back CREATE TABLE"
    );

    struct Cleanup<'a>(&'a Source, &'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            if let Ok(mut db) = pg::connect(self.0) {
                let _ = db.batch_execute(&format!(
                    "BEGIN READ WRITE; DROP TABLE IF EXISTS {}; COMMIT",
                    self.1
                ));
            }
        }
    }
    d.apply(&source)?;
    let table = Cleanup(&source, &path);
    assert!(
        d.apply(&source).is_err(),
        "an existing name must not be overwritten"
    );
    let row=conn.query_one(
        "SELECT relpersistence::text, obj_description(oid, 'pg_class'), reloptions,
                col_description(oid,2), (SELECT count(*) FROM pg_catalog.pg_index WHERE indrelid=c.oid)
         FROM pg_catalog.pg_class c WHERE c.oid=pg_catalog.to_regclass($1)",&[&path])?;
    assert_eq!(row.try_get::<_, String>(0)?, "u");
    assert_eq!(row.try_get::<_, String>(1)?, d.comment);
    assert_eq!(row.try_get::<_, Vec<String>>(2)?, ["fillfactor=75"]);
    assert_eq!(row.try_get::<_, String>(3)?, d.columns[1].comment);
    assert_eq!(row.try_get::<_, i64>(4)?, 2);
    let mut tx = conn.build_transaction().read_only(false).start()?;
    let row = tx.query_one(
        &format!("INSERT INTO {path} DEFAULT VALUES RETURNING id,normalized,created IS NOT NULL"),
        &[],
    )?;
    assert_eq!(row.try_get::<_, i64>(0)?, 1);
    assert_eq!(row.try_get::<_, String>(1)?, "open");
    assert!(row.try_get::<_, bool>(2)?);
    tx.rollback()?;
    drop(table);
    assert!(!exists(&mut conn)?);

    let partitioned = Design {
        name: d.name.clone(),
        schema: d.schema.clone(),
        columns: vec![col("year_id", "integer"), col("region", "text")],
        partition_by: "range".into(),
        partition_key: "year_id, region".into(),
        keys: vec![Key {
            primary: true,
            columns: vec!["year_id".into(), "region".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    partitioned.apply(&source)?;
    let table = Cleanup(&source, &path);
    let row = conn.query_one(
        "SELECT pg_catalog.pg_get_partkeydef(pg_catalog.to_regclass($1))",
        &[&path],
    )?;
    assert_eq!(row.try_get::<_, String>(0)?, "RANGE (year_id, region)");
    drop(table);
    assert!(!exists(&mut conn)?);
    Ok(())
}
