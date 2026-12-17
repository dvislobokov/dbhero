//! Run on the short-lived databases created by dev/test-drivers.sh.
use super::*;
use crate::db::{IDX, lab, server::Engine};

#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn mysql_table() -> Result<()> {
    exercise(Engine::Mysql)
}

#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn mariadb_table() -> Result<()> {
    exercise(Engine::Maria)
}

#[test]
#[ignore = "Requires disposable databases from dev/test-drivers.sh"]
fn sql_server_table() -> Result<()> {
    exercise(Engine::Ms)
}

fn exercise(engine: Engine) -> Result<()> {
    use anyhow::Context as _;
    let source = lab::network(engine)?;
    ensure!(
        std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
            && source.label() == "dbhero_test",
        "Use the isolated driver test script"
    );
    let ms = engine == Engine::Ms;
    let schema = if ms { "workbench" } else { "dbhero_test" };
    let options = Options::load(&source, schema)?;
    assert!(options.can_create && !options.types.is_empty());
    if ms {
        assert!(!Options::load(&source, "dbo")?.can_create);
    }
    let table = format!("qa_create_{}", uuid::Uuid::new_v4().simple());
    let design = Design {
        dialect: source.dialect(),
        schema: schema.into(),
        name: table.clone(),
        columns: vec![
            Column {
                name: "id".into(),
                data_type: "bigint".into(),
                not_null: true,
                identity: if ms { "IDENTITY" } else { "AUTO_INCREMENT" }.into(),
                ..Default::default()
            },
            Column {
                name: "label".into(),
                data_type: if ms { "nvarchar(60)" } else { "varchar(60)" }.into(),
                default: "'new'".into(),
                not_null: true,
                ..Default::default()
            },
            Column {
                name: "parent_id".into(),
                data_type: "bigint".into(),
                ..Default::default()
            },
            Column {
                name: "normalized".into(),
                data_type: if ms { "" } else { "varchar(60)" }.into(),
                generated: "lower(label)".into(),
                ..Default::default()
            },
        ],
        keys: vec![
            Key {
                primary: true,
                columns: vec!["id".into()],
                ..Default::default()
            },
            Key {
                columns: vec!["label".into(), "parent_id".into()],
                ..Default::default()
            },
        ],
        checks: vec![Check {
            name: String::new(),
            expression: "label <> ''".into(),
        }],
        foreign_keys: vec![ForeignKey {
            columns: vec!["parent_id".into()],
            ref_schema: schema.into(),
            ref_table: table.clone(),
            ref_columns: vec!["id".into()],
            ..Default::default()
        }],
        indexes: vec![Index {
            name: "idx_parent".into(),
            columns: vec!["parent_id".into()],
            include: if ms { vec!["label".into()] } else { Vec::new() },
            predicate: if ms {
                "parent_id IS NOT NULL".into()
            } else {
                String::new()
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    let exists = || -> Result<bool> {
        Ok(source
            .catalog()?
            .tables
            .iter()
            .any(|t| t.schema == schema && t.name == table))
    };
    assert!(!exists()?);
    let ddl = design.sql()?;
    assert_eq!(design.statements()?.len(), if ms { 2 } else { 1 });
    let mut invalid = design.clone();
    if ms {
        invalid.indexes[0].predicate = "missing_field IS NOT NULL".into();
    } else {
        invalid.foreign_keys[0].ref_table = "missing_parent".into();
    }
    invalid.sql()?;
    let err = invalid.apply(&source).expect_err("invalid DDL accepted");
    assert!(err.downcast_ref::<Unconfirmed>().is_none(), "{err:#}");
    assert!(
        !exists()?,
        "a failed constraint or secondary index left a table"
    );
    design.apply(&source).with_context(|| ddl.clone())?;
    assert!(exists()?);
    assert!(design.apply(&source).is_err());
    let t = source.describe(schema, &table)?;
    assert_eq!(t.primary, ["id"]);
    assert!(t.transactional && t.fields[0].defaulted && t.fields[3].generated);
    assert!(
        t.groups
            .iter()
            .any(|g| g.title == IDX && g.items.iter().any(|i| i.0.contains("idx_parent")))
    );
    assert!(t.links.iter().any(|k| !k.incoming && k.table == table));
    let path = source.table_name(schema, &table);
    let data = source.query(&format!("SELECT * FROM {path}"))?;
    assert!(data.rows.is_empty());
    assert_eq!(data.columns.len(), 4);
    Ok(())
}
