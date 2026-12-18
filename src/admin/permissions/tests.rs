use super::{
    AccessEditor, Dialect, Field, NONE, Principal, Privilege, Request, Role, Snapshot, Target,
    access,
};
use access::{Grant, Membership};

fn model() -> Snapshot {
    let mut snapshot = Snapshot::default();
    snapshot.dialect = Dialect::Pg;
    snapshot.database = "sales".into();
    snapshot.current = Principal::named("owner");
    snapshot.can_create_role = true;
    snapshot.can_create_schema = true;
    snapshot.roles = ["analyst", "owner", "alex"]
        .map(|name| Role {
            id: Principal::named(name),
            login: name != "analyst",
            can_assign: name == "analyst",
            can_own: true,
            can_admin: name == "analyst",
        })
        .into();
    snapshot
}

#[test]
fn schema_owner_change_never_keeps_a_grant_to_the_owner() {
    let mut a = AccessEditor::new(model(), &Request::Schema);
    assert_eq!(a.selection_index(), None);
    a.name = "reporting".into();
    a.choose(Field::Grantee, 0);
    assert!(a.preview().is_err());
    a.privileges.insert(Privilege::Usage);
    let p = a.preview().unwrap();
    assert!(p.blocked.is_none());
    assert!(
        p.sql
            .contains(r#"GRANT USAGE ON SCHEMA "reporting" TO "analyst""#)
    );
    a.choose(Field::Owner, 0);
    assert!(a.grantee.is_none() && a.privileges.is_empty());
    assert!(!a.preview().unwrap().sql.contains("GRANT"));
    a.choose(Field::Grantee, 1);
    a.privileges.insert(Privilege::Usage);
    a.choose(Field::Owner, NONE);
    assert!(a.grantee.is_none() && a.privileges.is_empty());
    a.reset();
    assert!(!a.dirty());
}

#[test]
fn search_preserves_principal_identity_and_the_membership_direction() {
    let mut snapshot = model();
    snapshot.memberships.push(Membership {
        role: Principal::named("analyst"),
        member: Principal::named("alex"),
    });
    let mut a = AccessEditor::new(snapshot, &Request::Roles);
    assert_eq!(a.selection_index(), Some(1));
    a.filter(" ALeX ");
    assert_eq!(a.visible, [2]);
    a.selected = Some(a.visible[0]);
    a.choose(Field::Parent, 0);
    a.filter("owner");
    let p = a.preview().unwrap();
    assert!(p.destructive && p.blocked.is_none());
    assert!(p.sql.contains(r#"REVOKE "analyst" FROM "alex""#));
    a.reset();
    a.selected = Some(1);
    a.choose(Field::Parent, 0);
    let p = a.preview().unwrap();
    assert!(!p.destructive);
    assert!(p.sql.contains(r#"GRANT "analyst" TO "owner""#));
}

#[test]
fn review_compares_direct_grants_and_blocks_unavailable_permissions() {
    let target = Target::Table {
        schema: "app".into(),
        name: "items".into(),
        view: false,
    };
    let mut snapshot = model();
    snapshot.target = Some(target.clone());
    snapshot.grantable.push(Privilege::Select);
    snapshot.grants.push(Grant {
        grantee: Principal::named("alex"),
        privilege: Privilege::Select,
        grantable: false,
    });
    let mut a = AccessEditor::new(snapshot, &Request::Privileges(target));
    a.selected = Some(2);
    a.privileges.insert(Privilege::Update);
    assert!(a.preview().unwrap().blocked.is_some());
    a.reset();
    a.revoke = true;
    a.privileges.insert(Privilege::Select);
    let p = a.preview().unwrap();
    assert!(p.blocked.is_none());
    assert!(p.destructive && !p.warnings.is_empty());
    assert_eq!(p.changes, [("alex".into(), "SELECT".into(), String::new())]);
    assert!(
        p.sql
            .contains(r#"REVOKE SELECT ON TABLE "app"."items" FROM "alex""#)
    );
}
