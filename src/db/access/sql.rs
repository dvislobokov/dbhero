use super::*;
use Dialect::{Maria, Ms, Mysql, Pg};

fn invalid_name() -> &'static str {
    localized(
        "Check the name, its length and any reserved or invisible characters.",
        "Проверьте имя, его длину, зарезервированные и невидимые символы.",
    )
}

fn name_ok(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn mysql_name(name: &str, max_chars: usize) -> bool {
    name.chars().count() <= max_chars
        && !name.ends_with(' ')
        && !name.contains('\\')
        && name.chars().all(|c| u32::from(c) <= 0xffff)
}

fn object_name(dialect: Dialect, name: &str) -> Result<()> {
    let fits = match dialect {
        Pg => name.len() <= 63,
        Ms => name.encode_utf16().count() <= 128 && !name.ends_with(' ') && !name.starts_with('#'),
        Mysql | Maria => mysql_name(name, 64) && !name.contains(['.', '/']),
        _ => false,
    };
    ensure!(fits && name_ok(name), invalid_name());
    Ok(())
}

impl Principal {
    fn sql(&self, dialect: Dialect) -> Result<String> {
        let name = &self.name;
        ensure!(name_ok(name), invalid_name());
        let quoted = dialect.ident(name, true);
        let reserved = name.eq_ignore_ascii_case("public");
        match (dialect, self.host.as_deref()) {
            (Pg | Ms, None) => {
                object_name(dialect, name)?;
                ensure!(!reserved, invalid_name());
                Ok(quoted)
            }
            (Maria, None) => {
                ensure!(
                    mysql_name(name, 128) && !reserved && !name.eq_ignore_ascii_case("none"),
                    invalid_name()
                );
                Ok(quoted)
            }
            (Mysql | Maria, Some(host)) => {
                let max = if dialect == Mysql { 32 } else { 128 };
                ensure!(
                    mysql_name(name, max) && name_ok(host) && mysql_name(host, 255),
                    invalid_name()
                );
                Ok(format!("{quoted}@{}", dialect.ident(host, true)))
            }
            _ => bail!(invalid_name()),
        }
    }

    pub(super) fn for_role(dialect: Dialect, name: &str) -> Self {
        Self {
            name: name.into(),
            host: (dialect == Mysql).then(|| "%".into()),
        }
    }
}

/// Database-level grants interpret wildcard characters even inside quoted
/// identifiers. Table grants and CREATE DATABASE take literal names instead.
pub(in crate::db) fn mysql_pattern(name: &str) -> String {
    name.replace('_', "\\_").replace('%', "\\%")
}

impl Target {
    pub(super) fn validate(&self, dialect: Dialect) -> Result<()> {
        ensure!(supports(dialect), unsupported());
        object_name(dialect, self.schema())?;
        ensure!(
            crate::db::create::supports(dialect, self.schema()),
            invalid_name()
        );
        if let Some(name) = self.table() {
            object_name(dialect, name)?;
        }
        Ok(())
    }

    fn sql(&self, dialect: Dialect) -> Result<String> {
        self.validate(dialect)?;
        let schema = dialect.ident(self.schema(), true);
        Ok(match self {
            Self::Schema(name) => match dialect {
                Pg => format!("SCHEMA {schema}"),
                Ms => format!("SCHEMA::{schema}"),
                Mysql | Maria => format!("{}.*", dialect.ident(&mysql_pattern(name), true)),
                _ => bail!(unsupported()),
            },
            Self::Table { name, .. } => {
                let prefix = match dialect {
                    Pg => "TABLE ",
                    Ms => "OBJECT::",
                    _ => "",
                };
                format!("{prefix}{schema}.{}", dialect.ident(name, true))
            }
        })
    }
}

fn grant_sql(
    dialect: Dialect,
    target: &Target,
    grantee: &Principal,
    selected: &[Privilege],
    revoke: bool,
) -> Result<String> {
    let allowed = privileges(dialect, target);
    ensure!(
        !selected.is_empty()
            && selected.len() <= allowed.len()
            && selected
                .iter()
                .enumerate()
                .all(|(i, p)| allowed.contains(p) && !selected[..i].contains(p)),
        localized(
            "Select distinct permissions for this object.",
            "Выберите права для этого объекта без повторов."
        )
    );
    let names = selected
        .iter()
        .map(|p| p.sql())
        .collect::<Vec<_>>()
        .join(", ");
    let object = target.sql(dialect)?;
    let account = grantee.sql(dialect)?;
    Ok(if revoke {
        format!("REVOKE {names} ON {object} FROM {account};")
    } else {
        format!("GRANT {names} ON {object} TO {account};")
    })
}

impl Change {
    pub(in crate::db) fn statements(&self, dialect: Dialect) -> Result<Vec<String>> {
        ensure!(supports(dialect), unsupported());
        let sql = match self {
            Self::CreateRole { name } => {
                let role = Principal::for_role(dialect, name).sql(dialect)?;
                if dialect == Pg {
                    ensure!(
                        !name.starts_with("pg_") && !name.eq_ignore_ascii_case("none"),
                        invalid_name()
                    );
                    format!("CREATE ROLE {role} NOLOGIN;")
                } else {
                    format!("CREATE ROLE {role};")
                }
            }
            Self::CreateSchema { name, owner, grant } => {
                let target = Target::Schema(name.clone());
                target.validate(dialect)?;
                let schema = dialect.ident(name, true);
                if dialect.mysql() {
                    // Both commands implicitly commit. Never leave a newly
                    // created database after a failed second statement.
                    ensure!(owner.is_none() && grant.is_none(), unsupported());
                    return Ok(vec![format!("CREATE DATABASE {schema};")]);
                }
                let mut sql = format!("CREATE SCHEMA {schema}");
                if let Some(owner) = owner {
                    sql.push_str(" AUTHORIZATION ");
                    sql.push_str(&owner.sql(dialect)?);
                }
                if let Some((grantee, selected)) = grant {
                    let grant = grant_sql(dialect, &target, grantee, selected, false)?;
                    if dialect == Ms {
                        // SQL Server requires CREATE SCHEMA in its own batch.
                        return Ok(vec![format!("{sql};"), grant]);
                    }
                    // PostgreSQL executes a nested GRANT as the specified
                    // schema owner, even without INHERIT on that membership.
                    format!("{sql}\n    {grant}")
                } else {
                    format!("{sql};")
                }
            }
            Self::Membership {
                role,
                member,
                revoke,
            } => {
                ensure!(
                    role != member,
                    localized(
                        "A role cannot contain itself.",
                        "Роль не может входить в саму себя."
                    )
                );
                ensure!(dialect != Maria || role.host.is_none(), invalid_name());
                let role = role.sql(dialect)?;
                let member = member.sql(dialect)?;
                if dialect == Ms {
                    let action = if *revoke { "DROP" } else { "ADD" };
                    format!("ALTER ROLE {role} {action} MEMBER {member};")
                } else if *revoke {
                    format!("REVOKE {role} FROM {member};")
                } else {
                    format!("GRANT {role} TO {member};")
                }
            }
            Self::Privileges {
                target,
                grantee,
                privileges,
                revoke,
            } => grant_sql(dialect, target, grantee, privileges, *revoke)?,
        };
        Ok(vec![sql])
    }
}
