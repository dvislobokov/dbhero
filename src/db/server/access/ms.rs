//! Use database principals only. No server login or user authentication
//! metadata is required. Each schema command is sent as a separate TDS batch.
use super::Profile;
use crate::{
    db::{
        access::{
            Change, Grant, Membership, Principal, Privilege, Role, Snapshot, Target, Unconfirmed,
            changed, localized, privileges,
        },
        server::mssql::Session,
    },
    editor::Dialect,
    i18n as tr,
};
use anyhow::{Context, Result, ensure};

pub(super) fn load(profile: &Profile, target: Option<&Target>) -> Result<Snapshot> {
    let mut conn = Session::for_create(profile)?;
    snapshot(&mut conn, &profile.options.database, target)
}

const BEGIN: &str = "SET XACT_ABORT ON; SET IMPLICIT_TRANSACTIONS OFF; SET LOCK_TIMEOUT 5000;
    BEGIN TRANSACTION;";
const ROLLBACK: &str = "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;";
const COMMIT: &str = "COMMIT TRANSACTION;";

pub(super) fn apply(profile: &Profile, change: &Change, statements: &[String]) -> Result<()> {
    let mut conn = Session::for_create(profile)?;
    let db = &profile.options.database;
    conn.command(BEGIN)?;
    let mut run = || -> Result<()> {
        snapshot(&mut conn, db, change.target())?.check(change)?;
        for sql in statements {
            conn.command(sql)?;
        }
        snapshot(&mut conn, db, change.result_target().as_ref())?.verify(change)
    };
    if let Err(e) = run() {
        if e.is::<tokio::time::error::Elapsed>() {
            conn.cancel_ddl();
        }
        let _ = conn.command(ROLLBACK);
        return Err(e);
    }
    match conn.command(COMMIT) {
        Ok(()) => Ok(()),
        Err(e)
            if e.downcast_ref::<tiberius::error::Error>()
                .and_then(|e| e.code())
                .is_some() =>
        {
            let _ = conn.command(ROLLBACK);
            Err(e)
        }
        Err(e) => Err(e.context(Unconfirmed)),
    }
}

const CAPABILITIES: &str = "
    SELECT DB_NAME(), USER_NAME(),
        CASE WHEN DATABASEPROPERTYEX(DB_NAME(),'Updateability')=N'READ_WRITE' THEN 1 ELSE 0 END,
        HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'CREATE SCHEMA'),
        HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'CREATE ROLE'),
        HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'VIEW DEFINITION'),
        HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'CONTROL')";

const PRINCIPALS: &str = "
    SELECT p.name, p.type, CONVERT(int,p.is_fixed_role),
        CASE WHEN p.type='R' AND (
                p.owning_principal_id=USER_ID()
                OR HAS_PERMS_BY_NAME(QUOTENAME(p.name),'ROLE','ALTER')=1
            ) THEN 1 ELSE 0 END,
        CASE WHEN p.type='R' THEN IS_ROLEMEMBER(p.name)
             ELSE HAS_PERMS_BY_NAME(QUOTENAME(p.name),'USER','IMPERSONATE') END
    FROM sys.database_principals p
    WHERE p.type IN ('S','U','G','E','X','R')
      AND (p.principal_id>4 OR p.principal_id=USER_ID())
    ORDER BY p.name";

const MEMBERSHIPS: &str = "
    SELECT r.name, u.name FROM sys.database_role_members m
    JOIN sys.database_principals r ON r.principal_id=m.role_principal_id
    JOIN sys.database_principals u ON u.principal_id=m.member_principal_id
    ORDER BY r.name, u.name";

fn snapshot(conn: &mut Session, db: &str, target: Option<&Target>) -> Result<Snapshot> {
    let rows = conn.metadata(CAPABILITIES, &[])?;
    let caps = rows.first().context(tr::driver_unavailable())?;
    ensure!(caps[0] == db && !caps[1].is_empty(), changed());
    let writable = caps[2] == "1";
    let visible = caps[5] == "1";
    let mut result = Snapshot {
        dialect: Dialect::Ms,
        database: db.into(),
        current: Principal::named(&caps[1]),
        target: target.cloned(),
        can_create_schema: writable && caps[3] == "1",
        can_create_role: writable && caps[4] == "1",
        warning: (!visible).then(|| localized(
            "Without VIEW DEFINITION, some users, roles and grants may be hidden. Object grants are read-only.",
            "Без права VIEW DEFINITION видны не все пользователи, роли и права. Права на объекты доступны только для просмотра.",
        ).into()),
        ..Default::default()
    };
    for row in conn.metadata(PRINCIPALS, &[])? {
        let id = Principal::named(&row[0]);
        let is_role = row[1] == "R";
        let fixed = row[2] == "1";
        let can_admin = writable && !fixed && is_role && row[3] == "1";
        let member = is_role && row[4] == "1";
        if member || caps[6] == "1" {
            result.schema_grant_owners.push(id.clone());
        }
        result.roles.push(Role {
            can_assign: is_role && !fixed,
            can_own: result.can_create_schema
                && !fixed
                && (id == result.current || row[4] == "1" || can_admin),
            can_admin,
            login: !is_role,
            id,
        });
    }
    result.memberships = conn
        .metadata(MEMBERSHIPS, &[])?
        .into_iter()
        .map(|r| Membership {
            role: Principal::named(&r[0]),
            member: Principal::named(&r[1]),
        })
        .collect();
    if let Some(target) = target {
        object(conn, &mut result, target, writable && visible)?;
    }
    Ok(result)
}

// Resolve a schema or a table/view in this database, preserving names and the
// exact object type. @P2 is empty only for a schema. Always return both IDs.
const TARGET: &str = "
    SELECT s.name, ISNULL(o.name,N''), ISNULL(RTRIM(o.type),N''),
           USER_NAME(COALESCE(o.principal_id,s.principal_id)),
           s.schema_id, COALESCE(o.object_id,s.schema_id)
    FROM sys.schemas s LEFT JOIN sys.objects o
      ON o.schema_id=s.schema_id AND o.name=@P2 AND o.type IN ('U','V') AND o.is_ms_shipped=0
    WHERE s.name=@P1 AND (@P2=N'' OR o.object_id IS NOT NULL)";

const PERMISSIONS: &str = "
    SELECT u.name, p.permission_name, p.state, p.minor_id,
           CASE WHEN p.grantor_principal_id=USER_ID() THEN 1 ELSE 0 END
    FROM sys.database_permissions p
    JOIN sys.database_principals u ON p.grantee_principal_id=u.principal_id
    WHERE p.class=CASE WHEN @P1=N'SCHEMA' THEN 3 ELSE 1 END
      AND p.major_id=CONVERT(int,@P2)
    ORDER BY u.name, p.permission_name";

// A plain effective SELECT (or similar permission) does not confer the
// ability to GRANT. Require effective access plus CONTROL or an explicit
// grant option on this object, its schema or the database.
const GRANTABLE: &str = "
    SELECT x.perm FROM (VALUES (N'SELECT'), (N'INSERT'), (N'UPDATE'), (N'DELETE'),
                                     (N'REFERENCES'), (N'EXECUTE'), (N'ALTER')) x(perm)
    WHERE HAS_PERMS_BY_NAME(@P1,@P2,x.perm)=1
      AND HAS_PERMS_BY_NAME(@P1,@P2,'VIEW DEFINITION')=1
      AND (HAS_PERMS_BY_NAME(@P1,@P2,'CONTROL')=1 OR EXISTS (
        SELECT 1 FROM sys.database_permissions p
        WHERE p.state='W' AND p.permission_name=x.perm AND p.minor_id=0
          AND p.grantee_principal_id=USER_ID() AND (
            p.class=0 OR (p.class=3 AND p.major_id=CONVERT(int,@P3))
            OR (@P2=N'OBJECT' AND p.class=1 AND p.major_id=CONVERT(int,@P4))
          )
      ))";

fn object(
    conn: &mut Session,
    result: &mut Snapshot,
    target: &Target,
    writable: bool,
) -> Result<()> {
    let schema = target.schema();
    let name = target.table().unwrap_or_default();
    let actual = conn.metadata(TARGET, &[schema, name])?;
    let row = actual.first().context(changed())?;
    let kind = match target {
        Target::Schema(_) => "",
        Target::Table { view: true, .. } => "V",
        Target::Table { view: false, .. } => "U",
    };
    ensure!(
        row[0] == schema && row[1] == name && row[2] == kind,
        changed()
    );
    if !row[3].is_empty() {
        result.owner = Some(Principal::named(&row[3]));
    }
    let schema = Dialect::Ms.ident(schema, true);
    let (class, qualified) = match target {
        Target::Schema(_) => ("SCHEMA", schema),
        Target::Table { .. } => (
            "OBJECT",
            format!("{schema}.{}", Dialect::Ms.ident(name, true)),
        ),
    };
    let allowed = privileges(Dialect::Ms, target);
    let schema_id = &row[4];
    let major_id = &row[5];
    if writable {
        for p in conn.metadata(GRANTABLE, &[&qualified, class, schema_id, major_id])? {
            if let Some(privilege) = Privilege::from_sql(&p[0])
                && allowed.contains(&privilege)
            {
                result.grantable.push(privilege);
            }
        }
    }
    for p in conn.metadata(PERMISSIONS, &[class, major_id])? {
        let Some(privilege) = Privilege::from_sql(&p[1]) else {
            continue;
        };
        if !allowed.contains(&privilege) {
            continue;
        }
        let grantee = Principal::named(&p[0]);
        let direct = p[3] == "0" && matches!(p[2].as_str(), "G" | "W");
        // REVOKE can remove a DENY. Never change denials, column exceptions,
        // grants with a different grantor or explicit grant options.
        if !direct || p[4] != "1" || p[2] == "W" {
            result.protected_grants.push((grantee.clone(), privilege));
        }
        if direct {
            result.grants.push(Grant {
                grantee,
                privilege,
                grantable: p[2] == "W",
            });
        }
    }
    Ok(())
}
