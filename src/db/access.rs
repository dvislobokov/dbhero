//! Schema and access management. SQL is rendered from a typed change, never
//! accepted from a preview buffer. Reads and writes use dedicated connections.
use super::Source;
use crate::{editor::Dialect, i18n::Language};
use anyhow::{Result, bail, ensure};
use std::fmt;

mod check;
mod pg;
mod sql;
pub(in crate::db) use sql::mysql_pattern;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod tests;

pub fn supports(dialect: Dialect) -> bool {
    matches!(
        dialect,
        Dialect::Pg | Dialect::Ms | Dialect::Mysql | Dialect::Maria
    )
}

/// Never split a display name to recover an account. MySQL accounts include
/// their Host, including roles. MariaDB roles have no Host component.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Principal {
    pub name: String,
    pub host: Option<String>,
}

impl Principal {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            host: None,
        }
    }
}

impl fmt::Display for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.host {
            Some(host) => write!(
                f,
                "{}@{}",
                Dialect::Mysql.ident(&self.name, true),
                Dialect::Mysql.ident(host, true)
            ),
            None => f.write_str(&self.name),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Role {
    pub id: Principal,
    pub login: bool,
    /// Valid on the role side of a membership. Login accounts can also be
    /// roles in PostgreSQL. SQL Server database users can only be members.
    pub can_assign: bool,
    /// The current user can designate this principal as a new schema's owner.
    pub can_own: bool,
    /// The current user can grant membership in this role.
    pub can_admin: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Membership {
    pub role: Principal,
    pub member: Principal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Privilege {
    Select,
    Insert,
    Update,
    Delete,
    References,
    Trigger,
    Truncate,
    Usage,
    Create,
    Alter,
    Index,
    ShowView,
    Execute,
}

impl Privilege {
    pub fn sql(self) -> &'static str {
        match self {
            Self::Select => "SELECT",
            Self::Insert => "INSERT",
            Self::Update => "UPDATE",
            Self::Delete => "DELETE",
            Self::References => "REFERENCES",
            Self::Trigger => "TRIGGER",
            Self::Truncate => "TRUNCATE",
            Self::Usage => "USAGE",
            Self::Create => "CREATE",
            Self::Alter => "ALTER",
            Self::Index => "INDEX",
            Self::ShowView => "SHOW VIEW",
            Self::Execute => "EXECUTE",
        }
    }

    pub(in crate::db) fn from_sql(sql: &str) -> Option<Self> {
        use Privilege::*;
        [
            Select, Insert, Update, Delete, References, Trigger, Truncate, Usage, Create, Alter,
            Index, ShowView, Execute,
        ]
        .into_iter()
        .find(|p| p.sql().eq_ignore_ascii_case(sql))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub grantee: Principal,
    pub privilege: Privilege,
    /// This grantee may grant the privilege to others.
    pub grantable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// MySQL and MariaDB use a database as the schema.
    Schema(String),
    Table {
        schema: String,
        name: String,
        view: bool,
    },
}

impl Target {
    pub fn schema(&self) -> &str {
        match self {
            Self::Schema(name) | Self::Table { schema: name, .. } => name,
        }
    }

    pub fn table(&self) -> Option<&str> {
        match self {
            Self::Schema(_) => None,
            Self::Table { name, .. } => Some(name),
        }
    }
}

/// Only supported privileges are offered. The server may further restrict
/// this list for the current principal and object (Snapshot::grantable).
pub fn privileges(dialect: Dialect, target: &Target) -> &'static [Privilege] {
    use Dialect::*;
    use Privilege::*;
    use Target::*;
    match (dialect, target) {
        (Pg, Schema(_)) => &[Usage, Create],
        (Pg, Table { view: false, .. }) => &[
            Select, Insert, Update, Delete, References, Trigger, Truncate,
        ],
        (Pg, Table { view: true, .. }) => &[Select, Insert, Update, Delete, Trigger],
        (Ms, Schema(_)) => &[Select, Insert, Update, Delete, References, Execute, Alter],
        (Ms, Table { .. }) => &[Select, Insert, Update, Delete, References, Alter],
        (Mysql | Maria, Schema(_)) => &[
            Select, Insert, Update, Delete, References, Trigger, Create, Alter, Index, ShowView,
            Execute,
        ],
        (Mysql | Maria, Table { view: false, .. }) => &[
            Select, Insert, Update, Delete, References, Trigger, Create, Alter, Index, ShowView,
        ],
        (Mysql | Maria, Table { view: true, .. }) => &[Select, Insert, Update, Delete, ShowView],
        (Sqlite | DuckDb | ClickHouse | Cassandra | Mongo | Redis, _) => &[],
    }
}

/// Direct grants and memberships visible to the current principal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub dialect: Dialect,
    pub database: String,
    pub current: Principal,
    pub target: Option<Target>,
    pub roles: Vec<Role>,
    pub memberships: Vec<Membership>,
    pub grants: Vec<Grant>,
    /// Privileges the current principal can grant on this target.
    pub grantable: Vec<Privilege>,
    pub can_create_schema: bool,
    pub can_create_role: bool,
    pub warning: Option<String>,
    // A grant by a different grantor, or a SQL Server DENY, must not be
    // silently replaced. Some servers also track grantors of memberships.
    pub(in crate::db) protected_grants: Vec<(Principal, Privilege)>,
    pub(in crate::db) protected_memberships: Vec<Membership>,
    pub(in crate::db) schema_grant_owners: Vec<Principal>,
    pub(in crate::db) owner: Option<Principal>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    CreateSchema {
        name: String,
        /// None leaves ownership with the current principal. MySQL and
        /// MariaDB do not have schema owners and require None.
        owner: Option<Principal>,
        /// Only an explicitly selected principal receives a grant.
        grant: Option<(Principal, Vec<Privilege>)>,
    },
    CreateRole {
        name: String,
    },
    Membership {
        role: Principal,
        member: Principal,
        revoke: bool,
    },
    Privileges {
        target: Target,
        grantee: Principal,
        privileges: Vec<Privilege>,
        revoke: bool,
    },
}

impl Snapshot {
    pub fn load(source: &Source, target: Option<&Target>) -> Result<Self> {
        if let Some(target) = target {
            target.validate(source.dialect())?;
        }
        crate::logging::operation(
            source,
            "access_options",
            || match source {
                Source::Postgres(_) => pg::load(source, target),
                Source::Server(profile) => profile.access_options(target),
                _ => bail!(unsupported()),
            },
            |snapshot| snapshot.roles.len(),
        )
    }
}

impl Change {
    pub fn target(&self) -> Option<&Target> {
        match self {
            Self::Privileges { target, .. } => Some(target),
            _ => None,
        }
    }

    pub(in crate::db) fn result_target(&self) -> Option<Target> {
        match self {
            Self::CreateSchema { name, .. } => Some(Target::Schema(name.clone())),
            _ => self.target().cloned(),
        }
    }

    /// Run before confirmation. The write rechecks this on its own connection.
    pub fn preflight(&self, source: &Source) -> Result<String> {
        let sql = self.sql(source.dialect())?;
        Snapshot::load(source, self.target())?.check(self)?;
        Ok(sql)
    }

    pub fn sql(&self, dialect: Dialect) -> Result<String> {
        Ok(self.statements(dialect)?.join("\n\n"))
    }

    pub fn apply(&self, source: &Source) -> Result<()> {
        let statements = self.statements(source.dialect())?;
        crate::logging::operation(
            source,
            "access_change",
            || match source {
                Source::Postgres(_) => pg::apply(source, self, &statements),
                Source::Server(profile) => profile.apply_access(self, &statements),
                _ => bail!(unsupported()),
            },
            |_| statements.len(),
        )
    }
}

#[derive(Debug)]
pub struct Unconfirmed;

impl fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(localized(
            "The server did not confirm the change. Refresh the catalog and permissions before retrying.",
            "Сервер не подтвердил изменение. Перед повтором обновите каталог и права.",
        ))
    }
}
impl std::error::Error for Unconfirmed {}

pub(in crate::db) fn localized(en: &'static str, ru: &'static str) -> &'static str {
    match Language::current() {
        Language::En => en,
        Language::Ru => ru,
    }
}

pub(in crate::db) fn denied() -> &'static str {
    localized(
        "The current account lacks the required permissions, or they could not be verified.",
        "У текущей учётной записи нет нужных прав или их не удалось подтвердить.",
    )
}

fn unsupported() -> &'static str {
    localized(
        "This operation is unavailable on this server.",
        "Эта операция недоступна на данном сервере.",
    )
}

pub(in crate::db) fn changed() -> &'static str {
    localized(
        "The object, account or permissions have changed. Refresh and review the selection.",
        "Объект, учётная запись или права изменились. Обновите данные и проверьте выбор.",
    )
}
