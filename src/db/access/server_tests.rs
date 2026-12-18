//! Disposable servers only. The driver script runs these after granting
//! limited schema, role and delegation permissions to the test account.
use super::*;
use crate::db::{lab, server::Engine};
use anyhow::Context as _;

#[test]
#[ignore = "Requires disposable PostgreSQL from dev/test-drivers.sh"]
fn postgres_access() -> Result<()> {
    exercise(lab::postgres()?, "public")
}

#[test]
#[ignore = "Requires disposable SQL Server from dev/test-drivers.sh"]
fn sql_server_access() -> Result<()> {
    exercise(lab::network(Engine::Ms)?, "dbo")
}

fn exercise(source: Source, schema: &str) -> Result<()> {
    ensure!(
        std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
            && source.label() == "dbhero_test",
        "Use the isolated driver test script"
    );
    let run = |change: Change| -> Result<()> {
        let sql = change.sql(source.dialect())?;
        assert_eq!(change.preflight(&source).with_context(|| sql.clone())?, sql);
        change.apply(&source).with_context(|| sql.clone())?;
        Snapshot::load(&source, change.result_target().as_ref())?.verify(&change)
    };
    let snapshot = Snapshot::load(&source, None)?;
    assert!(snapshot.can_create_schema && snapshot.can_create_role);
    let nonce = uuid::Uuid::new_v4().simple();
    let role = Principal::named(format!("qa_access_\"]{nonce}"));
    let user = Principal::named("qa_access_user");
    run(Change::CreateRole {
        name: role.name.clone(),
    })?;
    let snapshot = Snapshot::load(&source, None)?;
    assert!(
        snapshot
            .roles
            .iter()
            .any(|r| r.id == role && r.can_admin && !r.login)
    );
    assert!(snapshot.roles.iter().any(|r| r.id == user && r.login));
    let membership = |revoke| Change::Membership {
        role: role.clone(),
        member: user.clone(),
        revoke,
    };
    run(membership(false))?;
    assert!(membership(false).apply(&source).is_err());
    run(membership(true))?;
    assert!(membership(true).preflight(&source).is_err());

    let name = format!("qa_schema_\"]{nonce}");
    let target = Target::Schema(name.clone());
    let schema_permission = if source.pg() {
        Privilege::Usage
    } else {
        Privilege::Select
    };
    let create = |owner| Change::CreateSchema {
        name: name.clone(),
        owner: Some(owner),
        grant: Some((role.clone(), vec![schema_permission])),
    };
    assert!(create(user).preflight(&source).is_err());
    run(create(snapshot.current))?;
    let rights = |target, privilege, revoke| Change::Privileges {
        target,
        grantee: role.clone(),
        privileges: vec![privilege],
        revoke,
    };
    run(rights(target, schema_permission, true))?;

    let table = |name: &str, view| Target::Table {
        schema: schema.into(),
        name: name.into(),
        view,
    };
    for (name, view) in [("customers", false), ("customer_names", true)] {
        let target = table(name, view);
        assert!(Snapshot::load(&source, Some(&table(name, !view))).is_err());
        run(rights(target.clone(), Privilege::Select, false))?;
        let revoke = rights(target, Privilege::Select, true);
        run(revoke.clone())?;
        // A stale confirmation cannot repeat a revoke after metadata changed.
        assert!(revoke.apply(&source).is_err());
    }
    let denied = rights(table("orders", false), Privilege::Select, false);
    assert!(denied.sql(source.dialect()).is_ok());
    assert!(denied.preflight(&source).is_err());
    let e = denied
        .apply(&source)
        .expect_err("ordinary SELECT allowed delegation");
    assert!(!e.is::<Unconfirmed>());
    Ok(())
}
