use super::*;
use crate::{
    db::{Source, lab},
    editor::Dialect,
};

fn row(user: &str, host: &str, db: &str, rights: &str, columns: &str) -> Vec<String> {
    [user, host, db, rights, columns].map(String::from).to_vec()
}

#[test]
fn database_patterns_never_become_direct_grants() {
    let target = Target::Schema("qa_db".into());
    let mut snapshot = Snapshot {
        dialect: Dialect::Mysql,
        current: account("me", "%"),
        ..Default::default()
    };
    let scope = Scope {
        key: r"qa\_db",
        table: None,
        partial: false,
        target: &target,
    };
    let mut rights = Rights::default();
    let active = BTreeSet::new();
    let wildcards = [
        row("me", "%", "qa%", "Insert,Grant", ""),
        row("me", "%", "qa_db", "Update", ""),
    ];
    scope.collect(&mut snapshot, &active, &mut rights, &wildcards);
    assert!(snapshot.grants.is_empty() && !rights.grant_option && rights.held.is_empty());
    scope.collect(
        &mut snapshot,
        &active,
        &mut rights,
        &[
            wildcards[0].clone(),
            row("me", "%", r"qa\_db", "Select", ""),
            row("me", "host", r"qa\_db", "Delete,Grant", ""),
        ],
    );
    assert_eq!(snapshot.grants.len(), 2);
    assert_eq!(rights.held, BTreeSet::from([Privilege::Select]));
    assert!(!rights.grant_option);
    assert_eq!(snapshot.grants[1].grantee.host.as_deref(), Some("host"));
}

#[test]
fn active_roles_and_column_grants_retain_their_scope() {
    let target = table("customer_names", true);
    let mut snapshot = Snapshot {
        dialect: Dialect::Maria,
        current: account("me", "%"),
        ..Default::default()
    };
    let active = BTreeSet::from([Principal::named("active")]);
    let mut rights = Rights::default();
    let scope = Scope {
        key: target.schema(),
        table: target.table(),
        partial: false,
        target: &target,
    };
    scope.collect(
        &mut snapshot,
        &active,
        &mut rights,
        &[
            row(
                "active",
                "",
                "dbhero_test",
                "Select,Grant,Show view,Trigger",
                "",
            ),
            row("inactive", "", "dbhero_test", "Delete", "Select"),
        ],
    );
    assert!(rights.grant_option);
    assert!(
        rights.held.contains(&Privilege::ShowView) && !rights.held.contains(&Privilege::Delete)
    );
    assert!(
        !snapshot
            .grants
            .iter()
            .any(|g| g.privilege == Privilege::Trigger)
    );
    assert_eq!(
        snapshot.protected_grants,
        [(Principal::named("inactive"), Privilege::Select)]
    );
}

#[test]
fn distinguish_server_rejections_from_lost_acknowledgements() {
    let server = |code, state: &str| {
        submitted_error(Error::MySqlError(::mysql::MySqlError {
            code,
            state: state.into(),
            message: String::new(),
        }))
    };
    assert!(server(1142, "42000").to_string() == denied());
    assert!(!server(1396, "HY000").is::<Unconfirmed>());
    for e in [
        server(2013, "HY000"),
        server(1, "08007"),
        server(1, "40003"),
        submitted_error(Error::IoError(std::io::ErrorKind::TimedOut.into())),
    ] {
        assert!(e.is::<Unconfirmed>());
    }
}

fn table(name: &str, view: bool) -> Target {
    Target::Table {
        schema: "dbhero_test".into(),
        name: name.into(),
        view,
    }
}

fn fixture(engine: Engine) -> Result<Source> {
    let source = lab::network(engine)?;
    ensure!(
        std::env::var("DBHERO_TEST_WRITES").as_deref() == Ok("dbhero_test")
            && source.label() == "dbhero_test",
        "Use the isolated driver test script"
    );
    Ok(source)
}

#[test]
#[ignore = "Requires restricted MySQL fixture from dev/test-drivers.sh"]
fn restricted_mysql() -> Result<()> {
    restricted(Engine::Mysql)
}

#[test]
#[ignore = "Requires restricted MariaDB fixture from dev/test-drivers.sh"]
fn restricted_maria() -> Result<()> {
    restricted(Engine::Maria)
}

fn restricted(engine: Engine) -> Result<()> {
    let source = fixture(engine)?;
    let target = table("qa_edits", false);
    let snapshot = Snapshot::load(&source, Some(&target))?;
    assert_eq!(snapshot.current, account("dbhero", "%"));
    assert!(snapshot.warning.is_some());
    assert!(!snapshot.can_create_schema && !snapshot.can_create_role);
    assert!(snapshot.grantable.is_empty());
    assert!(
        snapshot
            .grants
            .iter()
            .any(|g| g.grantee == snapshot.current && g.privilege == Privilege::Update)
    );
    let denied = Change::Privileges {
        target,
        grantee: snapshot.current,
        privileges: vec![Privilege::Update],
        revoke: true,
    };
    assert!(denied.preflight(&source).is_err());
    assert!(denied.apply(&source).is_err());
    assert!(Snapshot::load(&source, Some(&table("customers", true))).is_err());
    assert!(Snapshot::load(&source, Some(&Target::Schema("other".into()))).is_err());
    Ok(())
}

#[test]
#[ignore = "Requires privileged MySQL fixture from dev/test-drivers.sh"]
fn manage_mysql() -> Result<()> {
    manage(Engine::Mysql)
}

#[test]
#[ignore = "Requires privileged MariaDB fixture from dev/test-drivers.sh"]
fn manage_maria() -> Result<()> {
    manage(Engine::Maria)
}

fn run(source: &Source, change: Change) -> Result<()> {
    let sql = change.preflight(source)?;
    assert_eq!(sql, change.sql(source.dialect())?);
    change.apply(source).with_context(|| sql)
}

fn manage(engine: Engine) -> Result<()> {
    let source = fixture(engine)?;
    let Source::Server(profile) = &source else {
        unreachable!()
    };
    let mut conn = connect(profile)?;
    let snapshot = Snapshot::load(&source, None)?;
    assert!(
        snapshot.can_create_schema && snapshot.can_create_role,
        "{snapshot:?}"
    );
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..16];
    let db = format!("qa_db_{suffix}");
    run(
        &source,
        Change::CreateSchema {
            name: db.clone(),
            owner: None,
            grant: None,
        },
    )?;
    assert!(source.catalog()?.siblings.contains(&db));
    conn.query_drop(format!("DROP DATABASE {}", source.ident(&db)))?;

    let role = |prefix| {
        account(
            &format!("{prefix}_{suffix}"),
            if engine == Engine::Mysql { "%" } else { "" },
        )
    };
    let parent = role("qa_parent");
    let child = role("qa_child");
    for id in [&parent, &child] {
        run(
            &source,
            Change::CreateRole {
                name: id.name.clone(),
            },
        )?;
    }
    let snapshot = Snapshot::load(&source, None)?;
    assert!(
        snapshot.warning.is_none()
            && snapshot
                .roles
                .iter()
                .any(|r| r.id == parent && r.can_admin && !r.login),
        "{snapshot:?}"
    );
    let membership = |revoke| Change::Membership {
        role: parent.clone(),
        member: child.clone(),
        revoke,
    };
    run(&source, membership(false))?;
    assert!(membership(false).apply(&source).is_err());
    assert!(
        Change::Membership {
            role: child.clone(),
            member: parent.clone(),
            revoke: false
        }
        .preflight(&source)
        .is_err()
    );
    run(&source, membership(true))?;

    for target in [
        Target::Schema(source.label()),
        table("customers", false),
        table("customer_names", true),
    ] {
        let privileges = if target.table() == Some("customer_names") {
            vec![Privilege::Select, Privilege::ShowView]
        } else {
            vec![Privilege::Select]
        };
        let change = |revoke| Change::Privileges {
            target: target.clone(),
            grantee: parent.clone(),
            privileges: privileges.clone(),
            revoke,
        };
        let sql = change(false).preflight(&source)?;
        assert_eq!(sql.contains(r"`dbhero\_test`.*"), target.table().is_none());
        run(&source, change(false))?;
        let snapshot = Snapshot::load(&source, Some(&target))?;
        assert!(privileges.iter().all(|p| {
            snapshot
                .grants
                .iter()
                .any(|g| g.grantee == parent && g.privilege == *p)
        }));
        assert!(change(false).apply(&source).is_err());
        run(&source, change(true))?;
        assert!(change(true).preflight(&source).is_err());
    }

    // Column-level grants must survive the table editor.
    let quoted = |id: &Principal| match &id.host {
        Some(_) => id.to_string(),
        None => source.ident(&id.name),
    };
    conn.query_drop(format!(
        "GRANT SELECT (id) ON dbhero_test.customers TO {}",
        quoted(&child)
    ))?;
    let change = Change::Privileges {
        target: table("customers", false),
        grantee: child.clone(),
        privileges: vec![Privilege::Select],
        revoke: false,
    };
    assert!(change.preflight(&source).is_err());
    for id in [&parent, &child] {
        conn.query_drop(format!("DROP ROLE {}", quoted(id)))?;
    }
    Ok(())
}
