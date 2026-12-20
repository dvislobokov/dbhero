use super::*;
use Dialect::{Maria, Ms, Mysql, Pg};
use Privilege::*;

fn id(name: &str) -> Principal {
    Principal::named(name)
}

fn account(name: &str, host: &str) -> Principal {
    Principal {
        name: name.into(),
        host: Some(host.into()),
    }
}

fn object() -> Target {
    Target::Table {
        schema: "sales".into(),
        name: "items".into(),
        view: false,
    }
}

fn rights(target: Target, grantee: Principal, privileges: Vec<Privilege>, revoke: bool) -> Change {
    Change::Privileges {
        target,
        grantee,
        privileges,
        revoke,
    }
}

fn membership(role: &str, member: &str, revoke: bool) -> Change {
    Change::Membership {
        role: id(role),
        member: id(member),
        revoke,
    }
}

fn schema(name: &str) -> Change {
    Change::CreateSchema {
        name: name.into(),
        owner: None,
        grant: None,
    }
}

fn sample() -> Snapshot {
    Snapshot {
        dialect: Pg,
        database: "db".into(),
        current: id("admin"),
        roles: ["admin", "team", "buyer", "user"]
            .into_iter()
            .map(|name| Role {
                id: id(name),
                login: name == "user",
                can_admin: name != "user",
                can_assign: true,
                can_own: name != "buyer",
            })
            .collect(),
        can_create_role: true,
        can_create_schema: true,
        target: Some(object()),
        grantable: vec![Select, Insert],
        ..Snapshot::default()
    }
}

#[test]
fn schema_preview_quotes_each_principal_and_preserves_batches() -> Result<()> {
    let change = Change::CreateSchema {
        name: "sales\"; DROP ROLE x; --".into(),
        owner: Some(id("me\"")),
        grant: Some((id("r\""), vec![Usage, Create])),
    };
    let expected = "CREATE SCHEMA \"sales\"\"; DROP ROLE x; --\" AUTHORIZATION \"me\"\"\"\n    GRANT USAGE, CREATE ON SCHEMA \"sales\"\"; DROP ROLE x; --\" TO \"r\"\"\";";
    assert_eq!(change.sql(Pg)?, expected);
    assert_eq!(change.statements(Pg)?, [expected]);
    let change = Change::CreateSchema {
        name: "a]".into(),
        owner: Some(id("m]e")),
        grant: Some((id("r]"), vec![Select])),
    };
    let batches = change.statements(Ms)?;
    assert_eq!(
        batches,
        [
            "CREATE SCHEMA [a]]] AUTHORIZATION [m]]e];",
            "GRANT SELECT ON SCHEMA::[a]]] TO [r]]];"
        ]
    );
    assert_eq!(change.sql(Ms)?, batches.join("\n\n"));
    assert!(change.sql(Maria).is_err());
    assert!(change.sql(Mysql).is_err());
    assert_eq!(
        schema("new_schema").sql(Pg)?,
        "CREATE SCHEMA \"new_schema\";"
    );
    Ok(())
}

#[test]
fn quoted_accounts_keep_host_and_database_patterns_separate() -> Result<()> {
    let user = account("al`@ice", "%.corp");
    assert_ne!(user, account("al`@ice", "localhost"));
    let db = "te_st%";
    let quoted = "`al``@ice`@`%.corp`";
    assert_eq!(user.to_string(), quoted);
    for dialect in [Mysql, Maria] {
        assert_eq!(schema(db).sql(dialect)?, "CREATE DATABASE `te_st%`;");
        let grant = rights(
            Target::Schema(db.into()),
            user.clone(),
            vec![Select, Execute],
            false,
        );
        assert_eq!(
            grant.sql(dialect)?,
            format!("GRANT SELECT, EXECUTE ON `te\\_st\\%`.* TO {quoted};")
        );
        let target = Target::Table {
            schema: db.into(),
            name: "i`tems".into(),
            view: false,
        };
        let revoke = rights(target, user.clone(), vec![Select], true);
        assert_eq!(
            revoke.sql(dialect)?,
            format!("REVOKE SELECT ON `te_st%`.`i``tems` FROM {quoted};")
        );
    }
    assert!(
        rights(object(), id("user"), vec![Select], false)
            .sql(Mysql)
            .is_err()
    );
    assert!(
        rights(object(), user.clone(), vec![Select], false)
            .sql(Pg)
            .is_err()
    );
    let assign = Change::Membership {
        role: id("team"),
        member: user,
        revoke: false,
    };
    assert_eq!(assign.sql(Maria)?, format!("GRANT `team` TO {quoted};"));
    assert!(assign.sql(Mysql).is_err());
    Ok(())
}

#[test]
fn roles_are_created_without_login_or_password() -> Result<()> {
    let role = Change::CreateRole {
        name: "Readers".into(),
    };
    assert_eq!(role.sql(Pg)?, "CREATE ROLE \"Readers\" NOLOGIN;");
    assert_eq!(role.sql(Ms)?, "CREATE ROLE [Readers];");
    assert_eq!(role.sql(Mysql)?, "CREATE ROLE `Readers`@`%`;");
    assert_eq!(role.sql(Maria)?, "CREATE ROLE `Readers`;");
    assert_eq!(
        membership("team", "me", false).sql(Pg)?,
        "GRANT \"team\" TO \"me\";"
    );
    assert_eq!(
        membership("team", "me", true).sql(Pg)?,
        "REVOKE \"team\" FROM \"me\";"
    );
    assert_eq!(
        membership("a]", "b]", false).sql(Ms)?,
        "ALTER ROLE [a]]] ADD MEMBER [b]]];"
    );
    assert_eq!(
        membership("team", "me", true).sql(Ms)?,
        "ALTER ROLE [team] DROP MEMBER [me];"
    );
    assert!(membership("team", "team", false).sql(Pg).is_err());
    let revoke = rights(object(), id("team"), vec![Select, Update], true);
    assert_eq!(
        revoke.sql(Pg)?,
        "REVOKE SELECT, UPDATE ON TABLE \"sales\".\"items\" FROM \"team\";"
    );
    assert_eq!(
        revoke.sql(Ms)?,
        "REVOKE SELECT, UPDATE ON OBJECT::[sales].[items] FROM [team];"
    );
    Ok(())
}

#[test]
fn unsupported_targets_control_characters_and_truncation_are_blocked() {
    for name in ["", " ", "a\0b", "bad\nname", "a\u{202e}b"] {
        for d in [Pg, Ms, Maria, Mysql] {
            assert!(schema(name).sql(d).is_err());
        }
    }
    for (dialect, name) in [
        (Pg, "pg_hidden"),
        (Pg, "information_schema"),
        (Ms, "SYS"),
        (Mysql, "mysql"),
        (Maria, "a/b"),
        (Mysql, "a.b"),
        (Mysql, "e\\f"),
    ] {
        assert!(schema(name).sql(dialect).is_err());
    }
    assert!(schema(&"я".repeat(32)).sql(Pg).is_err());
    assert!(schema(&"😀".repeat(65)).sql(Ms).is_err());
    assert!(
        Change::CreateRole {
            name: "u".repeat(33)
        }
        .sql(Mysql)
        .is_err()
    );
    assert!(
        Change::CreateRole {
            name: "public".into()
        }
        .sql(Pg)
        .is_err()
    );
    assert!(
        Change::CreateRole {
            name: "NONE".into()
        }
        .sql(Maria)
        .is_err()
    );
    for d in [Dialect::Sqlite, Dialect::Mongo] {
        assert!(!supports(d) && privileges(d, &object()).is_empty());
        assert!(schema("test").sql(d).is_err());
    }
    let source = Source::demo();
    assert!(Snapshot::load(&source, None).is_err());
    assert!(schema("test").preflight(&source).is_err());
    assert!(schema("test").apply(&source).is_err());
}

#[test]
fn supported_privileges_depend_on_engine_and_target_kind() {
    let db = Target::Schema("sales".into());
    let view = Target::Table {
        schema: "sales".into(),
        name: "items".into(),
        view: true,
    };
    for d in [Pg, Ms, Maria, Mysql] {
        for target in [&db, &object(), &view] {
            let allowed = privileges(d, target);
            assert!(!allowed.is_empty());
            for &p in allowed {
                assert_eq!(Privilege::from_sql(&p.sql().to_ascii_lowercase()), Some(p));
            }
        }
    }
    for (target, invalid) in [
        (db, vec![Select]),
        (view, vec![Truncate]),
        (object(), vec![Execute]),
        (object(), vec![]),
        (object(), vec![Select, Select]),
    ] {
        assert!(rights(target, id("team"), invalid, false).sql(Pg).is_err());
    }
    assert!(Privilege::from_sql("ALL").is_none());
    assert!(
        rights(object(), id("team"), vec![Trigger], false)
            .sql(Ms)
            .is_err()
    );
}

#[test]
fn only_complete_direct_changes_can_be_confirmed() -> Result<()> {
    let mut snapshot = sample();
    let grant = rights(object(), id("team"), vec![Select, Insert], false);
    let revoke = rights(object(), id("team"), vec![Select, Insert], true);
    snapshot.check(&grant)?;
    assert!(snapshot.check(&revoke).is_err());
    assert!(
        snapshot
            .check(&rights(object(), id("missing"), vec![Select], false))
            .is_err()
    );
    assert!(
        snapshot
            .check(&rights(object(), id("team"), vec![Select, Update], false))
            .is_err()
    );
    snapshot.target = None;
    assert!(snapshot.check(&grant).is_err());
    snapshot.target = grant.result_target();
    snapshot.grants.push(Grant {
        grantee: id("team"),
        privilege: Select,
        grantable: false,
    });
    assert!(snapshot.verify(&grant).is_err());
    assert!(snapshot.check(&grant).is_err());
    assert!(snapshot.check(&revoke).is_err());
    snapshot.grants.push(Grant {
        grantee: id("team"),
        privilege: Insert,
        grantable: false,
    });
    snapshot.verify(&grant)?;
    snapshot.check(&revoke)?;
    snapshot.protected_grants.push((id("team"), Select));
    assert!(snapshot.check(&revoke).is_err());
    snapshot.grants.clear();
    assert!(snapshot.check(&grant).is_err());
    snapshot.verify(&revoke)?;
    Ok(())
}

#[test]
fn ownership_and_membership_checks_use_current_metadata() -> Result<()> {
    let mut snapshot = sample();
    snapshot.target = None;
    let edge = |role: &str, member: &str| Membership {
        role: id(role),
        member: id(member),
    };
    let add = membership("team", "buyer", false);
    let remove = membership("team", "buyer", true);
    snapshot.check(&add)?;
    assert!(snapshot.check(&remove).is_err());
    snapshot
        .memberships
        .extend([edge("team", "buyer"), edge("buyer", "user")]);
    snapshot.verify(&add)?;
    snapshot.check(&remove)?;
    assert!(snapshot.check(&add).is_err());
    snapshot.protected_memberships.push(edge("team", "buyer"));
    assert!(snapshot.check(&remove).is_err());
    snapshot.roles.last_mut().unwrap().can_admin = true;
    assert!(snapshot.check(&membership("user", "team", false)).is_err());
    snapshot.roles.last_mut().unwrap().can_admin = false;
    assert!(snapshot.check(&membership("user", "admin", false)).is_err());
    let create = |owner: &str, recipient: &str| Change::CreateSchema {
        name: "new".into(),
        owner: Some(id(owner)),
        grant: Some((id(recipient), vec![Usage])),
    };
    snapshot.check(&create("team", "user"))?;
    assert!(snapshot.check(&create("buyer", "user")).is_err());
    assert!(snapshot.check(&create("team", "unknown")).is_err());
    assert!(snapshot.check(&create("team", "team")).is_err());
    snapshot.can_create_schema = false;
    assert!(snapshot.check(&schema("new")).is_err());
    let role = Change::CreateRole { name: "new".into() };
    snapshot.check(&role)?;
    snapshot.can_create_role = false;
    assert!(snapshot.check(&role).is_err());
    Ok(())
}
