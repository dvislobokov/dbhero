//! MySQL and MariaDB commit access changes implicitly. Use a fresh connection,
//! check the current principal and object there, then submit exactly one command.
use super::super::{Engine, Profile, maria};
use crate::db::access::{
    Change, Grant, Membership, Principal, Privilege, Role, Snapshot, Target, Unconfirmed, changed,
    denied, localized, mysql_pattern, privileges,
};
use crate::i18n as tr;
use ::mysql::{Conn, Error, prelude::Queryable};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

#[cfg(test)]
mod tests;

pub(super) fn load(profile: &Profile, target: Option<&Target>) -> Result<Snapshot> {
    snapshot(&mut connect(profile)?, profile, target)
}

fn connect(profile: &Profile) -> Result<Conn> {
    let timeout = profile
        .options
        .statement_time()
        .unwrap_or(Duration::from_secs(30));
    let mut conn =
        maria::connect_with_read_timeout(profile, Some(timeout + Duration::from_secs(2)))?;
    conn.query_drop("SET SESSION lock_wait_timeout=5, SESSION innodb_lock_wait_timeout=5")?;
    Ok(conn)
}

pub(super) fn apply(profile: &Profile, change: &Change, statements: &[String]) -> Result<()> {
    let [sql] = statements else {
        anyhow::bail!(changed())
    };
    let mut conn = connect(profile)?;
    let before = snapshot(&mut conn, profile, change.target())?;
    before.check(change)?;
    if profile.engine == Engine::Maria {
        // A grantee might have disappeared since the permission check. GRANT
        // must never turn that race into an implicit CREATE USER.
        conn.query_drop(
            "SET SESSION sql_mode=CONCAT_WS(',',NULLIF(@@sql_mode,''),'NO_AUTO_CREATE_USER')",
        )?;
    }
    // MySQL cannot prepare every account-management statement. Only the
    // renderer's single, rechecked command reaches the text protocol.
    conn.query_drop(sql).map_err(submitted_error)?;
    // An acknowledged GRANT can still return a warning. Verify its effect
    // where the caller can see the full catalog. Never attempt a rollback.
    if before.warning.is_none() && !matches!(change, Change::CreateSchema { .. }) {
        let after = snapshot(&mut conn, profile, change.target()).context(Unconfirmed)?;
        ensure!(
            after.warning.is_none() && after.verify(change).is_ok(),
            Unconfirmed
        );
    }
    Ok(())
}

fn submitted_error(error: Error) -> anyhow::Error {
    match &error {
        Error::MySqlError(e) if matches!(e.code, 1044 | 1045 | 1142 | 1143 | 1227 | 1698) => {
            anyhow::Error::new(error).context(denied())
        }
        Error::MySqlError(e) if matches!(e.code, 1205 | 1969 | 3024) => {
            anyhow::Error::new(error).context(tr::query_timeout())
        }
        Error::MySqlError(e)
            if !e.state.starts_with("08")
                && e.state != "40003"
                && !matches!(e.code, 1927 | 2006 | 2013 | 2055) =>
        {
            error.into()
        }
        _ => anyhow::Error::new(error).context(Unconfirmed),
    }
}

fn account(name: &str, host: &str) -> Principal {
    Principal {
        name: name.into(),
        host: (!host.is_empty()).then(|| host.into()),
    }
}

// mysql.* access can be limited to individual, non-secret columns. When it
// isn't available, INFORMATION_SCHEMA still exposes the caller's own grants.
fn catalog(
    conn: &mut Conn,
    snapshot: &mut Snapshot,
    sql: &str,
    args: &[&str],
) -> Result<Option<Vec<Vec<String>>>> {
    match maria::metadata(conn, sql, args) {
        Ok(rows) => Ok(Some(rows)),
        Err(error)
            if matches!(error.downcast_ref::<Error>(), Some(Error::MySqlError(e))
            if matches!(e.code, 1044 | 1142 | 1143 | 1227 | 1356)) =>
        {
            snapshot.warning = Some(localized(
                "Limited access to the mysql catalog. Only visible accounts, roles and direct grants are shown.",
                "Доступ к каталогу mysql ограничен. Показаны только доступные учётные записи, роли и прямые права.",
            ).into());
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn snapshot(conn: &mut Conn, profile: &Profile, target: Option<&Target>) -> Result<Snapshot> {
    let maria = profile.engine == Engine::Maria;
    let (database, user, version, read_only): (String, String, String, bool) = conn
        .query_first_opt("SELECT DATABASE(), CURRENT_USER(), VERSION(), @@GLOBAL.read_only")?
        .transpose()?
        .context(tr::driver_unavailable())?;
    ensure!(
        database == profile.options.database && version.contains("MariaDB") == maria,
        changed()
    );
    if let Some(target) = target {
        ensure!(target.schema() == database, changed());
        if let Target::Table { name, view, .. } = target {
            let kind: Option<String> = conn
                .exec_first_opt(
                    "SELECT TABLE_TYPE FROM information_schema.TABLES
                 WHERE CAST(TABLE_SCHEMA AS BINARY)=CAST(? AS BINARY)
                   AND CAST(TABLE_NAME AS BINARY)=CAST(? AS BINARY)",
                    (&database, name),
                )?
                .transpose()?;
            ensure!(
                match kind.as_deref() {
                    Some("BASE TABLE" | "SYSTEM VERSIONED") => !view,
                    Some("VIEW") => *view,
                    _ => false,
                },
                changed()
            );
        }
    }
    // CURRENT_USER() names the account actually selected by the server.
    // The username can contain '@', so split only at the last separator.
    let (name, host) = user.rsplit_once('@').context(denied())?;
    ensure!(!name.is_empty() && !host.is_empty(), denied());
    let mut snapshot = Snapshot {
        dialect: profile.engine.dialect(),
        database,
        current: account(name, host),
        target: target.cloned(),
        ..Snapshot::default()
    };
    let active = active_roles(conn, maria)?;
    let global = global_permissions(conn, &snapshot, &active)?;
    snapshot.can_create_role = global.create_role;
    snapshot.can_create_schema = global.rights.held.contains(&Privilege::Create);
    principals(conn, &mut snapshot, &active, global.admin_roles)?;
    if let Some(target) = target {
        let partial = !maria
            && conn
                .query_first_opt::<bool, _>("SELECT @@GLOBAL.partial_revokes")?
                .transpose()?
                .context(tr::driver_unavailable())?;
        let mut rights = if partial {
            Rights::default()
        } else {
            global.rights
        };
        object_permissions(conn, &mut snapshot, target, &active, partial, &mut rights)?;
        if partial && matches!(target, Target::Schema(name) if name.contains(['%', '_'])) {
            snapshot.warning = Some(localized(
                "With partial_revokes enabled, database grants for names containing % or _ are read-only.",
                "При включённом partial_revokes права на базы с % или _ в имени доступны только для просмотра.",
            ).into());
        } else if rights.grant_option {
            snapshot.grantable = privileges(snapshot.dialect, target)
                .iter()
                .copied()
                .filter(|p| rights.held.contains(p))
                .collect();
        }
    }
    if read_only {
        snapshot.warning = Some(
            localized(
                "The server is read-only.",
                "Сервер доступен только для чтения.",
            )
            .into(),
        );
        snapshot.can_create_role = false;
        snapshot.can_create_schema = false;
        snapshot.grantable.clear();
        snapshot
            .roles
            .iter_mut()
            .for_each(|role| role.can_admin = false);
    }
    Ok(snapshot)
}

fn active_roles(conn: &mut Conn, maria: bool) -> Result<BTreeSet<Principal>> {
    let sql = if maria {
        "SELECT ROLE_NAME,'' FROM information_schema.ENABLED_ROLES WHERE ROLE_NAME IS NOT NULL"
    } else {
        "SELECT ROLE_NAME,ROLE_HOST FROM information_schema.ENABLED_ROLES"
    };
    Ok(maria::metadata(conn, sql, &[])?
        .iter()
        .map(|r| account(&r[0], &r[1]))
        .collect())
}

// MySQL uses one namespace for users and roles. CREATE ROLE produces a
// locked account, but roles may later be unlocked. MariaDB marks roles
// explicitly and their identity never includes an @host.
fn principals(
    conn: &mut Conn,
    snapshot: &mut Snapshot,
    active: &BTreeSet<Principal>,
    admin_all: bool,
) -> Result<()> {
    let maria = snapshot.dialect == crate::editor::Dialect::Maria;
    let users = if maria {
        "SELECT User,Host,is_role FROM mysql.user WHERE User<>''"
    } else {
        "SELECT User,Host,account_locked FROM mysql.user WHERE User<>''"
    };
    let mut roles = BTreeMap::new();
    roles.insert(snapshot.current.clone(), true);
    for row in catalog(conn, snapshot, users, &[])?.unwrap_or_default() {
        let id = account(&row[0], &row[1]);
        if row[1] == "localhost"
            && matches!(
                row[0].as_str(),
                "mysql.infoschema" | "mysql.session" | "mysql.sys" | "mariadb.sys"
            )
        {
            continue;
        }
        roles.insert(id, row[2] == "N");
    }
    let edges = if maria {
        "SELECT `Role`,'',User,Host FROM mysql.roles_mapping"
    } else {
        "SELECT FROM_USER,FROM_HOST,TO_USER,TO_HOST FROM mysql.role_edges"
    };
    let applicable = if maria {
        "SELECT ROLE_NAME,'',GRANTEE,'',IS_GRANTABLE,IS_DEFAULT IS NOT NULL FROM information_schema.APPLICABLE_ROLES"
    } else {
        "SELECT ROLE_NAME,ROLE_HOST,GRANTEE,GRANTEE_HOST,IS_GRANTABLE,0 FROM information_schema.APPLICABLE_ROLES
         WHERE IS_MANDATORY='NO'"
    };
    let mut admins = BTreeSet::new();
    let mut visible = Vec::new();
    for row in maria::metadata(conn, applicable, &[])? {
        let role = account(&row[0], &row[1]);
        if row[4] == "YES" && (maria || active.contains(&role)) {
            admins.insert(role.clone());
        }
        // In MariaDB only direct user grants have a non-NULL IS_DEFAULT.
        // A nested role can itself have a name that looks like user@host.
        let member = if maria && row[5] == "1" {
            snapshot.current.clone()
        } else {
            account(&row[2], &row[3])
        };
        roles.entry(role.clone()).or_insert(false);
        visible.push(Membership { role, member });
    }
    snapshot.memberships = match catalog(conn, snapshot, edges, &[])? {
        Some(rows) => rows
            .iter()
            .map(|r| Membership {
                role: account(&r[0], &r[1]),
                member: account(&r[2], &r[3]),
            })
            .collect(),
        None => visible,
    };
    let assigned: BTreeSet<_> = snapshot.memberships.iter().map(|edge| &edge.role).collect();
    for (id, login) in roles {
        let can_assign = !login || (!maria && assigned.contains(&id));
        snapshot.roles.push(Role {
            can_assign,
            login,
            can_admin: can_assign && (admin_all || admins.contains(&id)),
            id,
            ..Role::default()
        });
    }
    Ok(())
}

// Static privileges and GRANT OPTION combine across the global, database
// and table scopes. A dynamic privilege's grant option is independent.
#[derive(Default)]
struct Rights {
    held: BTreeSet<Privilege>,
    grant_option: bool,
}

#[derive(Default)]
struct Global {
    rights: Rights,
    create_role: bool,
    admin_roles: bool,
}

// INFORMATION_SCHEMA represents GRANTEE as a single string. Build the
// comparison value from the actual identity. Never parse it into SQL.
fn grantee(id: &Principal) -> String {
    format!("'{}'@'{}'", id.name, id.host.as_deref().unwrap_or_default())
}

fn global_permissions(
    conn: &mut Conn,
    snapshot: &Snapshot,
    active: &BTreeSet<Principal>,
) -> Result<Global> {
    let ids = std::iter::once(&snapshot.current)
        .chain(active)
        .map(grantee)
        .collect::<Vec<_>>();
    let params = ids.iter().map(String::as_str).collect::<Vec<_>>();
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = format!(
        "SELECT PRIVILEGE_TYPE,IS_GRANTABLE FROM information_schema.USER_PRIVILEGES
        WHERE CAST(GRANTEE AS BINARY) IN ({placeholders})"
    );
    let mut result = Global::default();
    let maria = snapshot.dialect == crate::editor::Dialect::Maria;
    for row in maria::metadata(conn, &sql, &params)? {
        let name = row[0].to_ascii_uppercase();
        if let Some(p) = Privilege::from_sql(&name) {
            result.rights.held.insert(p);
            result.rights.grant_option |= row[1] == "YES";
        }
        result.create_role |= name == "CREATE USER" || (!maria && name == "CREATE ROLE");
        result.admin_roles |= !maria && matches!(name.as_str(), "SUPER" | "ROLE_ADMIN");
    }
    if maria && !result.create_role {
        let sql = format!(
            "SELECT 1 FROM information_schema.SCHEMA_PRIVILEGES
            WHERE CAST(GRANTEE AS BINARY) IN ({placeholders}) AND TABLE_SCHEMA='mysql'
            AND PRIVILEGE_TYPE='INSERT' LIMIT 1"
        );
        result.create_role = result.rights.held.contains(&Privilege::Insert)
            || !maria::metadata(conn, &sql, &params)?.is_empty();
    }
    Ok(result)
}

// Read exactly the supported privilege flags, never password or authentication
// data. Both queries return User, Host, database key, table/schema privileges
// and column privileges. mysql.db stores patterns. tables_priv stores names.
const DATABASE_GRANTS: &str = "
    SELECT User,Host,Db,CONCAT_WS(',',
        IF(Select_priv='Y','SELECT',NULL),IF(Insert_priv='Y','INSERT',NULL),
        IF(Update_priv='Y','UPDATE',NULL),IF(Delete_priv='Y','DELETE',NULL),
        IF(References_priv='Y','REFERENCES',NULL),IF(Trigger_priv='Y','TRIGGER',NULL),
        IF(Create_priv='Y','CREATE',NULL),IF(Alter_priv='Y','ALTER',NULL),
        IF(Index_priv='Y','INDEX',NULL),IF(Show_view_priv='Y','SHOW VIEW',NULL),
        IF(Execute_priv='Y','EXECUTE',NULL),IF(Grant_priv='Y','GRANT',NULL)), ''
    FROM mysql.db WHERE CAST(Db AS BINARY)=? OR CAST(? AS BINARY) LIKE CAST(Db AS BINARY)";
const TABLE_GRANTS: &str = "
    SELECT User,Host,Db,Table_priv,Column_priv FROM mysql.tables_priv
    WHERE CAST(Db AS BINARY)=? AND CAST(Table_name AS BINARY)=?";

fn grants(
    conn: &mut Conn,
    snapshot: &mut Snapshot,
    db_key: &str,
    table: Option<&str>,
) -> Result<Vec<Vec<String>>> {
    let database = snapshot.database.clone();
    let rows = match table {
        Some(name) => catalog(conn, snapshot, TABLE_GRANTS, &[&database, name])?,
        None => catalog(conn, snapshot, DATABASE_GRANTS, &[db_key, &database])?,
    };
    if let Some(rows) = rows {
        return Ok(rows);
    }
    let current = &snapshot.current;
    let host = current.host.as_deref().context(denied())?;
    let id = grantee(current);
    if let Some(name) = table {
        let args = [&current.name[..], host, &id, &database, name];
        // Whole-table REVOKE can remove grants on individual columns too.
        let mut rows = maria::metadata(
            conn,
            "SELECT ?,?,TABLE_SCHEMA,CONCAT(PRIVILEGE_TYPE,IF(IS_GRANTABLE='YES',',GRANT','')),''
             FROM information_schema.TABLE_PRIVILEGES WHERE CAST(GRANTEE AS BINARY)=?
             AND CAST(TABLE_SCHEMA AS BINARY)=? AND CAST(TABLE_NAME AS BINARY)=?",
            &args,
        )?;
        rows.extend(maria::metadata(
            conn,
            "SELECT DISTINCT ?,?,TABLE_SCHEMA,'',PRIVILEGE_TYPE
             FROM information_schema.COLUMN_PRIVILEGES WHERE CAST(GRANTEE AS BINARY)=?
             AND CAST(TABLE_SCHEMA AS BINARY)=? AND CAST(TABLE_NAME AS BINARY)=?",
            &args,
        )?);
        Ok(rows)
    } else {
        maria::metadata(
            conn,
            "SELECT ?,?,TABLE_SCHEMA,CONCAT(PRIVILEGE_TYPE,IF(IS_GRANTABLE='YES',',GRANT','')),''
             FROM information_schema.SCHEMA_PRIVILEGES WHERE CAST(GRANTEE AS BINARY)=?
             AND (CAST(TABLE_SCHEMA AS BINARY)=? OR CAST(? AS BINARY) LIKE CAST(TABLE_SCHEMA AS BINARY))",
            &[&current.name, host, &id, db_key, &database],
        )
    }
}

fn object_permissions(
    conn: &mut Conn,
    snapshot: &mut Snapshot,
    target: &Target,
    active: &BTreeSet<Principal>,
    partial: bool,
    rights: &mut Rights,
) -> Result<()> {
    let pattern = mysql_pattern(target.schema());
    for table in std::iter::once(None).chain(target.table().map(Some)) {
        let key = if table.is_some() || partial {
            target.schema()
        } else {
            &pattern
        };
        let rows = grants(conn, snapshot, key, table)?;
        let scope = Scope {
            key,
            table,
            partial,
            target,
        };
        scope.collect(snapshot, active, rights, &rows);
    }
    Ok(())
}

struct Scope<'a> {
    key: &'a str,
    table: Option<&'a str>,
    partial: bool,
    target: &'a Target,
}

impl Scope<'_> {
    fn collect(
        &self,
        snapshot: &mut Snapshot,
        active: &BTreeSet<Principal>,
        rights: &mut Rights,
        rows: &[Vec<String>],
    ) {
        let allowed = privileges(snapshot.dialect, self.target);
        // Both engines prefer a literal database match. Their ordering of
        // competing wildcard patterns differs. Never combine those rights.
        let mut keys: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for row in rows {
            keys.entry((&row[0], &row[1])).or_default().insert(&row[2]);
        }
        for row in rows {
            let principal = account(&row[0], &row[1]);
            let exact = row[2] == self.key;
            if !exact
                && (self.partial || self.table.is_some() || keys[&(&row[0], &row[1])].len() != 1)
            {
                continue;
            }
            let grantable = row[3].split(',').any(|p| p.eq_ignore_ascii_case("GRANT"));
            let held = row[3].split(',').filter_map(Privilege::from_sql);
            if principal == snapshot.current || active.contains(&principal) {
                rights.grant_option |= grantable;
                rights.held.extend(held.clone());
            }
            // Inherited, global and wildcard grants never appear as exact
            // object grants that can be individually revoked in this editor.
            if !exact || self.table != self.target.table() {
                continue;
            }
            snapshot
                .grants
                .extend(held.filter(|p| allowed.contains(p)).map(|privilege| Grant {
                    grantee: principal.clone(),
                    privilege,
                    grantable,
                }));
            snapshot.protected_grants.extend(
                row[4]
                    .split(',')
                    .filter_map(Privilege::from_sql)
                    .map(|p| (principal.clone(), p)),
            );
        }
    }
}
