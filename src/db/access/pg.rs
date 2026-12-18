//! PostgreSQL role and ACL inspection. Qualify objects by OID after resolving
//! their explicit schema and relation kind. Never resolve a supplied search path.
use super::*;
use crate::db::pg::connect;
use anyhow::Context;
use postgres::{Transaction, error::SqlState};

const SETTINGS: &str = "
    SET LOCAL search_path TO pg_catalog, pg_temp;
    SET LOCAL standard_conforming_strings=on;
    SET LOCAL lock_timeout='5s'";

pub(super) fn load(source: &Source, target: Option<&Target>) -> Result<Snapshot> {
    let mut client = connect(source)?;
    let mut tx = client.build_transaction().read_only(true).start()?;
    tx.batch_execute(SETTINGS)?;
    let result = snapshot(&mut tx, &source.label(), target)?;
    tx.rollback()?;
    Ok(result)
}

pub(super) fn apply(source: &Source, change: &Change, statements: &[String]) -> Result<()> {
    let mut client = connect(source)?;
    let mut tx = client.build_transaction().read_only(false).start()?;
    tx.batch_execute(SETTINGS)?;
    let db = source.label();
    snapshot(&mut tx, &db, change.target())?.check(change)?;
    for sql in statements {
        // Extended query protocol accepts only one command per statement.
        if let Err(e) = tx.execute(sql.as_str(), &[]) {
            if e.code() == Some(&SqlState::INSUFFICIENT_PRIVILEGE) {
                return Err(anyhow::Error::new(e).context(denied()));
            }
            return Err(e.into());
        }
    }
    snapshot(&mut tx, &db, change.result_target().as_ref())?.verify(change)?;
    if let Err(e) = tx.commit() {
        if let Some(code) = e.code().map(SqlState::code)
            && !code.starts_with("08")
            && code != "40003"
            && !code.starts_with("57P")
        {
            return Err(e.into());
        }
        return Err(anyhow::Error::new(e).context(Unconfirmed));
    }
    Ok(())
}

fn snapshot(tx: &mut Transaction<'_>, db: &str, target: Option<&Target>) -> Result<Snapshot> {
    let row = tx.query_one(
        "SELECT current_database()::text, current_user::text, current_setting('server_version_num')::int,
                NOT pg_is_in_recovery(), has_database_privilege(current_database(), 'CREATE'),
                rolsuper OR rolcreaterole
         FROM pg_roles WHERE rolname = current_user", &[],
    )?;
    let database: String = row.try_get(0)?;
    ensure!(database == db, changed());
    let v16 = row.try_get::<_, i32>(2)? >= 160000;
    let writable: bool = row.try_get(3)?;
    let mut result = Snapshot {
        dialect: Dialect::Pg,
        database,
        current: Principal::named(row.try_get::<_, String>(1)?),
        can_create_schema: writable && row.try_get(4)?,
        can_create_role: writable && row.try_get(5)?,
        target: target.cloned(),
        ..Default::default()
    };

    // PG16 separated SET from membership and stopped allowing CREATEROLE
    // alone to grant arbitrary non-superuser roles.
    let ownership = if v16 { "SET" } else { "MEMBER" };
    for row in tx.query(
        "SELECT r.rolname::text, r.rolcanlogin, pg_has_role(r.oid, $1),
                me.rolsuper OR (NOT $2 AND me.rolcreaterole AND NOT r.rolsuper)
                    OR pg_has_role(r.oid, 'MEMBER WITH ADMIN OPTION')
         FROM pg_roles r CROSS JOIN pg_roles me WHERE me.rolname = current_user
         ORDER BY r.rolname",
        &[&ownership, &v16],
    )? {
        let name: String = row.try_get(0)?;
        let assignable = name != "pg_database_owner";
        result.roles.push(Role {
            id: Principal::named(name),
            login: row.try_get(1)?,
            can_assign: assignable,
            can_own: result.can_create_schema && row.try_get(2)?,
            can_admin: writable && assignable && row.try_get(3)?,
        });
    }

    // PG16 can record several grantors for one edge. Superusers administer
    // memberships as the bootstrap superuser (OID 10).
    for row in tx.query(
        "SELECT r.rolname::text, u.rolname::text,
                bool_and(m.grantor = CASE WHEN me.rolsuper THEN 10::oid ELSE me.oid END)
         FROM pg_auth_members m
         JOIN pg_roles r ON r.oid=m.roleid JOIN pg_roles u ON u.oid=m.member
         CROSS JOIN pg_roles me WHERE me.rolname=current_user
         GROUP BY r.rolname, u.rolname ORDER BY r.rolname, u.rolname",
        &[],
    )? {
        let membership = Membership {
            role: Principal::named(row.try_get::<_, String>(0)?),
            member: Principal::named(row.try_get::<_, String>(1)?),
        };
        if v16 && !row.try_get::<_, bool>(2)? {
            result.protected_memberships.push(membership.clone());
        }
        result.memberships.push(membership);
    }

    if let Some(target) = target {
        object(tx, &mut result, target, writable)?;
    }
    Ok(result)
}

const SCHEMA: &str = "
    SELECT n.oid, pg_get_userbyid(n.nspowner)::text,
           ARRAY(SELECT p FROM unnest($2::text[]) p
                 WHERE has_schema_privilege(n.oid, p || ' WITH GRANT OPTION'))
    FROM pg_namespace n WHERE n.nspname=$1";

const RELATION: &str = "
    SELECT c.oid, pg_get_userbyid(c.relowner)::text,
           ARRAY(SELECT p FROM unnest($4::text[]) p
                 WHERE has_schema_privilege(n.oid,'USAGE')
                   AND (c.relkind <> 'm' OR p='SELECT')
                   AND has_table_privilege(c.oid, p || ' WITH GRANT OPTION'))
    FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE n.nspname=$1 AND c.relname=$2 AND c.relkind IN ('r','p','f','v','m')
      AND (c.relkind IN ('v','m'))=$3";

const ACL: &str = "
    WITH target AS (
        SELECT nspowner AS owner, nspacl AS acl FROM pg_namespace WHERE $2 AND oid=$1
        UNION ALL
        SELECT relowner, relacl FROM pg_class WHERE NOT $2 AND oid=$1
    )
    SELECT CASE WHEN a.grantee=0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee)::text END,
           a.privilege_type, bool_or(a.is_grantable),
           bool_and(CASE WHEN pg_has_role(t.owner, 'USAGE') THEN a.grantor=t.owner
                         ELSE pg_has_role(a.grantor, 'USAGE') END)
    FROM target t CROSS JOIN LATERAL aclexplode(t.acl) a
    GROUP BY a.grantee, a.privilege_type ORDER BY 1, 2";

fn object(
    tx: &mut Transaction<'_>,
    result: &mut Snapshot,
    target: &Target,
    writable: bool,
) -> Result<()> {
    let allowed = privileges(Dialect::Pg, target);
    let list = allowed.iter().map(|p| p.sql()).collect::<Vec<_>>();
    let row = match target {
        Target::Schema(schema) => tx.query_opt(SCHEMA, &[schema, &list])?,
        Target::Table { schema, name, view } => {
            tx.query_opt(RELATION, &[schema, name, view, &list])?
        }
    }
    .context(changed())?;
    let oid: u32 = row.try_get(0)?;
    result.owner = Some(Principal::named(row.try_get::<_, String>(1)?));
    if writable {
        result.grantable = row
            .try_get::<_, Vec<String>>(2)?
            .iter()
            .filter_map(|s| Privilege::from_sql(s))
            .collect();
    }
    let schema = target.table().is_none();
    for row in tx.query(ACL, &[&oid, &schema])? {
        let Some(privilege) = Privilege::from_sql(row.try_get(1)?) else {
            continue;
        };
        if !allowed.contains(&privilege) {
            continue;
        }
        let grantee = Principal::named(row.try_get::<_, String>(0)?);
        if !row.try_get::<_, bool>(3)? {
            result.protected_grants.push((grantee.clone(), privilege));
        }
        result.grants.push(Grant {
            grantee,
            privilege,
            grantable: row.try_get(2)?,
        });
    }
    if !schema {
        // REVOKE on a table also removes the matching column grants. They
        // are outside this editor's scope and must survive the operation.
        for row in tx.query(
            "SELECT DISTINCT pg_get_userbyid(a.grantee)::text, a.privilege_type
             FROM pg_attribute c CROSS JOIN LATERAL aclexplode(c.attacl) a
             WHERE c.attrelid=$1 AND c.attnum>0 AND NOT c.attisdropped AND a.grantee<>0",
            &[&oid],
        )? {
            if let Some(privilege) = Privilege::from_sql(row.try_get(1)?) {
                result
                    .protected_grants
                    .push((Principal::named(row.try_get::<_, String>(0)?), privilege));
            }
        }
    }
    Ok(())
}
