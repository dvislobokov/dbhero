use super::*;
use std::collections::{HashMap, HashSet};

impl Snapshot {
    /// Some servers accept a GRANT or REVOKE with a warning and apply only
    /// part of it. Verify direct rights in the same transaction before commit.
    pub(in crate::db) fn verify(&self, change: &Change) -> Result<()> {
        let matches_grants = |id: &Principal, selected: &[Privilege], revoke: bool| {
            selected.iter().all(|p| {
                self.grants
                    .iter()
                    .any(|g| g.grantee == *id && g.privilege == *p)
                    != revoke
            })
        };
        let ok = match change {
            Change::CreateSchema { owner, grant, .. } => {
                self.owner.as_ref() == Some(owner.as_ref().unwrap_or(&self.current))
                    && grant
                        .as_ref()
                        .is_none_or(|(id, selected)| matches_grants(id, selected, false))
            }
            Change::CreateRole { name } => self.roles.iter().any(|r| {
                r.id == Principal::for_role(self.dialect, name) && r.can_assign && !r.login
            }),
            Change::Membership {
                role,
                member,
                revoke,
            } => {
                self.memberships
                    .iter()
                    .any(|e| e.role == *role && e.member == *member)
                    != *revoke
            }
            Change::Privileges {
                grantee,
                privileges,
                revoke,
                ..
            } => matches_grants(grantee, privileges, *revoke),
        };
        ensure!(
            ok && self.target == change.result_target(),
            localized(
                "The server did not confirm the full change.",
                "Сервер не подтвердил все запрошенные изменения."
            )
        );
        Ok(())
    }

    fn role(&self, id: &Principal) -> Result<&Role> {
        self.roles
            .iter()
            .find(|r| r.id == *id)
            .ok_or_else(|| anyhow::anyhow!(changed()))
    }

    fn grantee(&self, id: &Principal) -> Result<()> {
        self.role(id)?;
        if self.dialect == Dialect::Ms {
            ensure!(
                id != &self.current && !id.name.eq_ignore_ascii_case("dbo"),
                denied()
            );
        }
        Ok(())
    }

    /// Check direct and indirect membership before adding another edge. The
    /// server also checks cycles, including memberships hidden from this user.
    fn would_cycle(&self, role: &Principal, member: &Principal) -> bool {
        let mut parents: HashMap<_, Vec<_>> = HashMap::new();
        for edge in &self.memberships {
            parents.entry(&edge.member).or_default().push(&edge.role);
        }
        let mut seen = HashSet::new();
        let mut stack = vec![role];
        while let Some(node) = stack.pop() {
            if node == member {
                return true;
            }
            if seen.insert(node)
                && let Some(next) = parents.get(node)
            {
                stack.extend(next.iter().copied());
            }
        }
        false
    }

    /// Fast feedback for an editor. The same check is repeated against fresh
    /// metadata before confirmation and again immediately before execution.
    pub fn check(&self, change: &Change) -> Result<()> {
        change.statements(self.dialect)?;
        match change {
            Change::CreateSchema { owner, grant, .. } => {
                ensure!(self.can_create_schema, denied());
                if let Some(owner) = owner {
                    ensure!(self.role(owner)?.can_own, denied());
                }
                if let Some((grantee, _)) = grant {
                    self.grantee(grantee)?;
                    let owner = owner.as_ref().unwrap_or(&self.current);
                    ensure!(
                        grantee != owner,
                        localized(
                            "The owner already has access. Choose another grantee.",
                            "Владелец уже имеет доступ. Выберите другого получателя прав."
                        )
                    );
                    ensure!(
                        self.dialect != Dialect::Ms
                            || owner == &self.current
                            || self.schema_grant_owners.contains(owner),
                        localized(
                            "Cannot verify permission to grant access under this owner.",
                            "Не удалось подтвердить право выдавать доступ при этом владельце."
                        )
                    );
                }
            }
            Change::CreateRole { name } => {
                ensure!(self.can_create_role, denied());
                let id = Principal::for_role(self.dialect, name);
                ensure!(
                    !self.roles.iter().any(|r| r.id == id),
                    localized(
                        "A principal with this name already exists.",
                        "Пользователь или роль с этим именем уже существует."
                    )
                );
            }
            Change::Membership {
                role,
                member,
                revoke,
            } => {
                let parent = self.role(role)?;
                let recipient = self.role(member)?;
                ensure!(parent.can_assign && parent.can_admin, denied());
                if self.dialect == Dialect::Ms {
                    ensure!(
                        (recipient.login || recipient.can_assign)
                            && !member.name.eq_ignore_ascii_case("dbo"),
                        denied()
                    );
                }
                let edge = Membership {
                    role: role.clone(),
                    member: member.clone(),
                };
                ensure!(
                    self.memberships.contains(&edge) == *revoke,
                    localized(
                        "Choose an existing direct membership to revoke or a new one to grant.",
                        "Для отзыва выберите существующее прямое членство, для назначения — новое."
                    )
                );
                ensure!(!self.protected_memberships.contains(&edge), denied());
                ensure!(
                    *revoke || !self.would_cycle(role, member),
                    localized(
                        "This would create a role membership cycle.",
                        "Нельзя создать цикл членства в ролях."
                    )
                );
            }
            Change::Privileges {
                target,
                grantee,
                privileges,
                revoke,
            } => {
                ensure!(
                    self.target.as_ref() == Some(target)
                        && (!self.dialect.mysql() || target.schema() == self.database),
                    changed()
                );
                self.grantee(grantee)?;
                for &privilege in privileges {
                    ensure!(self.grantable.contains(&privilege), denied());
                    let direct = self
                        .grants
                        .iter()
                        .any(|g| g.grantee == *grantee && g.privilege == privilege);
                    ensure!(
                        direct == *revoke,
                        localized(
                            "Grant only new permissions or revoke existing direct grants.",
                            "Для выдачи выберите новые права, для отзыва — уже выданные напрямую."
                        )
                    );
                    ensure!(
                        !self
                            .protected_grants
                            .iter()
                            .any(|(id, p)| id == grantee && *p == privilege),
                        localized(
                            "Another grantor, a denial or a column permission prevents this change.",
                            "Изменению препятствует другой выдавший права пользователь, запрет или право на столбец."
                        )
                    );
                }
            }
        }
        Ok(())
    }
}
