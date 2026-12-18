//! Only the disposable fixtures from dev/test-drivers.sh may run these.
use super::*;
use crate::db::{lab, server::Engine};

#[test]
#[ignore = "Requires isolated PostgreSQL write fixture"]
fn postgres_table() -> Result<()> {
    exercise(None)
}

#[test]
#[ignore = "Requires isolated MySQL write fixture"]
fn mysql_table() -> Result<()> {
    exercise(Some(Engine::Mysql))
}

#[test]
#[ignore = "Requires isolated MariaDB write fixture"]
fn maria_table() -> Result<()> {
    exercise(Some(Engine::Maria))
}

#[test]
#[ignore = "Requires isolated SQL Server write fixture"]
fn sql_server_table() -> Result<()> {
    exercise(Some(Engine::Ms))
}

fn exercise(engine: Option<Engine>) -> Result<()> {
    ensure!(
        std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test"),
        "Use the isolated driver test script"
    );
    let source = match engine {
        Some(engine) => lab::network(engine)?,
        None => lab::postgres()?,
    };
    ensure!(
        source.label() == "dbhero_test",
        "Use the isolated driver test script"
    );
    let dialect = source.dialect();
    let schema = if dialect.mysql() {
        "dbhero_test"
    } else {
        "workbench"
    };
    if !dialect.mysql() {
        let readonly = if dialect == Dialect::Pg {
            "public"
        } else {
            "dbo"
        };
        let mut denied = Draft::load(&source, &TableId::new(readonly, "customers"))?;
        assert!(!denied.original.can_alter);
        denied.name = "no_access".into();
        assert!(denied.preview().is_err());
    }
    let suffix = uuid::Uuid::new_v4().simple();
    let id = TableId::new(schema, format!("qa_alter_{suffix}"));
    let index = format!("ix_{suffix}");
    let mut design = create::Design {
        dialect,
        schema: schema.to_owned(),
        name: id.name.clone(),
        columns: ["id", "amount", "obsolete"]
            .iter()
            .map(|name| create::Column {
                name: name.to_string(),
                data_type: "int".into(),
                not_null: *name == "id",
                ..Default::default()
            })
            .collect(),
        keys: vec![create::Key {
            primary: true,
            columns: vec!["id".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    design.apply(&source)?;
    let mut draft = Draft::load(&source, &id)?;
    assert!(draft.original.can_alter && draft.original.can_rename && draft.original.can_index);
    assert!(draft.columns[0].primary && !draft.columns[0].can_drop);
    assert!(draft.columns[1].can_modify && draft.columns[1].can_rename);
    let mut stale = draft.clone();
    stale.name = format!("stale_{suffix}");

    draft.columns[1].name = "units".into();
    draft.columns[1].data_type = "bigint".into();
    draft.columns[1].not_null = true;
    draft.columns[1].default = "4".into();
    draft.columns.pop();
    draft.columns.push(Column {
        name: "score".into(),
        data_type: "int".into(),
        not_null: true,
        default: "3".into(),
        ..Default::default()
    });
    draft.indexes.push(Index {
        name: index.clone(),
        columns: vec!["score".into()],
        ..Default::default()
    });
    let preview = draft.preview()?;
    assert_eq!(draft.preflight(&source)?, preview.sql);
    assert_eq!(preview.changes, 4);
    assert!(preview.destructive && !preview.warnings.is_empty());
    if dialect.mysql() {
        assert_eq!(sql::render(&draft)?.commands().len(), 1);
    }
    draft.apply(&source)?;
    assert!(stale.preflight(&source).is_err());
    assert!(stale.apply(&source).is_err());
    let mut next = Draft::load(&source, &id)?;
    assert!(
        next.columns
            .iter()
            .map(|c| c.name.as_str())
            .eq(["id", "units", "score"])
    );
    assert!(next.columns[1].not_null && !next.columns[1].default.is_empty());
    assert!(
        next.columns[1]
            .data_type
            .to_ascii_lowercase()
            .starts_with("bigint")
    );
    assert!(next.indexes.iter().any(|i| i.name == index && i.can_drop));

    // Failure at the final RENAME must not leave the preceding ADD behind.
    design.name = format!("occupied_{suffix}");
    if dialect == Dialect::Pg {
        design.indexes.push(create::Index {
            name: format!("partial_{suffix}"),
            columns: vec!["amount".into()],
            predicate: "obsolete IS NOT NULL".into(),
            ..Default::default()
        });
    }
    design.apply(&source)?;
    if dialect == Dialect::Pg {
        let mut partial = Draft::load(&source, &TableId::new(schema, &design.name))?;
        partial.columns.pop();
        assert!(
            partial.preview().is_err(),
            "DROP would silently remove a partial index"
        );
        partial.indexes.retain(|i| !i.can_drop);
        partial.preview()?;
    }
    let mut invalid = next.clone();
    invalid.name = design.name;
    invalid.columns.push(Column {
        name: "must_rollback".into(),
        data_type: "int".into(),
        ..Default::default()
    });
    invalid.preview()?;
    assert!(invalid.apply(&source).is_err());
    next = Draft::load(&source, &id)?;
    assert_eq!(next.columns.len(), 3);

    next.name = format!("renamed_{suffix}");
    next.columns[1].default.clear();
    next.indexes.retain(|i| i.name != index);
    next.columns.pop();
    next.apply(&source)?;
    let renamed = Draft::load(&source, &TableId::new(schema, next.name))?;
    assert_eq!(renamed.columns.len(), 2);
    assert!(renamed.columns[1].default.is_empty());
    assert!(!renamed.indexes.iter().any(|i| i.name == index));
    assert!(Draft::load(&source, &id).is_err());
    Ok(())
}
