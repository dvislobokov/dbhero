use super::*;
use access::{Change, Principal, Privilege, Role, Snapshot, Target};
use fields::{OptionRow, Spec, heading, line, note, properties};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;
mod view;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Schema,
    Members,
    NewRole,
    Permissions,
}

const NONE: usize = usize::MAX;

pub(super) struct AccessEditor {
    data: Snapshot,
    page: Page,
    pub name: String,
    visible: Vec<usize>,
    selected: Option<usize>,
    parent: Option<usize>,
    owner: Option<usize>,
    grantee: Option<usize>,
    revoke: bool,
    privileges: BTreeSet<Privilege>,
}

impl AccessEditor {
    pub fn new(data: Snapshot, request: &Request) -> Self {
        let page = match request {
            Request::Schema => Page::Schema,
            Request::Privileges(_) => Page::Permissions,
            _ => Page::Members,
        };
        let selected = data
            .roles
            .iter()
            .position(|role| role.id == data.current)
            .or_else(|| (!data.roles.is_empty()).then_some(0));
        Self {
            visible: (0..data.roles.len()).collect(),
            data,
            selected,
            page,
            parent: None,
            owner: None,
            grantee: None,
            name: String::new(),
            revoke: false,
            privileges: BTreeSet::new(),
        }
    }

    pub(super) fn selection_index(&self) -> Option<usize> {
        self.selected.filter(|_| self.page != Page::Schema)
    }

    pub fn dirty(&self) -> bool {
        !self.name.is_empty()
            || self.owner.is_some()
            || self.grantee.is_some()
            || self.parent.is_some()
            || !self.privileges.is_empty()
    }

    fn reset(&mut self) {
        self.owner = None;
        self.grantee = None;
        self.parent = None;
        self.revoke = false;
        self.privileges.clear();
        self.name.clear();
    }

    pub fn filter(&mut self, text: &str) {
        let needle = text.trim().to_lowercase();
        self.visible = self
            .data
            .roles
            .iter()
            .enumerate()
            .filter(|(_, r)| needle.is_empty() || r.id.to_string().to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect();
    }

    fn principal(&self, idx: Option<usize>) -> anyhow::Result<&Principal> {
        idx.and_then(|i| self.data.roles.get(i))
            .map(|r| &r.id)
            .ok_or_else(|| anyhow::anyhow!(tr::select_principal()))
    }

    fn selected_role(&self) -> Option<&Role> {
        self.selected.and_then(|i| self.data.roles.get(i))
    }

    fn has_role(&self, role: &Principal) -> bool {
        self.selected_role().is_some_and(|r| {
            self.data
                .memberships
                .iter()
                .any(|e| e.member == r.id && e.role == *role)
        })
    }

    fn options(&self, include: impl Fn(usize, &Role) -> bool) -> Vec<OptionRow> {
        self.data
            .roles
            .iter()
            .enumerate()
            .filter(|(i, r)| include(*i, r))
            .map(|(i, r)| OptionRow(i, r.id.to_string()))
            .collect()
    }

    pub fn specs(&self) -> Vec<Spec> {
        let mut specs = vec![];
        match self.page {
            Page::Schema => {
                let mysql = self.data.dialect.mysql();
                specs.push(Spec::Text(
                    Field::Name,
                    self.name.clone(),
                    if mysql {
                        "database_name"
                    } else {
                        "schema_name"
                    },
                    true,
                ));
                if !mysql {
                    let mut owners = vec![OptionRow(NONE, self.data.current.to_string())];
                    owners.extend(self.options(|_, r| r.can_own && r.id != self.data.current));
                    specs.push(Spec::List(
                        Field::Owner,
                        owners,
                        Some(self.owner.unwrap_or(NONE)),
                    ));
                    let owner = self
                        .owner
                        .map(|i| &self.data.roles[i].id)
                        .unwrap_or(&self.data.current);
                    let mut recipients = vec![OptionRow(NONE, ddl::none().into())];
                    recipients.extend(self.options(|_, r| r.id != *owner));
                    specs.push(Spec::List(
                        Field::Grantee,
                        recipients,
                        Some(self.grantee.unwrap_or(NONE)),
                    ));
                }
            }
            Page::NewRole => specs.push(Spec::Text(
                Field::Name,
                self.name.clone(),
                "role_name",
                true,
            )),
            Page::Members => {
                let parents =
                    self.options(|i, r| self.selected != Some(i) && r.can_assign && r.can_admin);
                if !parents.is_empty() {
                    specs.push(Spec::List(Field::Parent, parents, self.parent))
                }
            }
            Page::Permissions => (),
        }
        specs
    }

    pub fn choose(&mut self, field: Field, index: usize) {
        let picked = (index != NONE).then_some(index);
        match field {
            Field::Parent => {
                self.parent = picked;
                self.revoke = picked.is_some_and(|i| self.has_role(&self.data.roles[i].id));
            }
            Field::Grantee => {
                self.grantee = picked;
                self.privileges.clear();
            }
            Field::Owner => {
                self.owner = picked;
                if self.grantee == picked
                    || (picked.is_none()
                        && self.principal(self.grantee).ok() == Some(&self.data.current))
                {
                    self.grantee = None;
                    self.privileges.clear();
                }
            }
            _ => (),
        }
    }

    fn checked(&self) -> anyhow::Result<Vec<Privilege>> {
        anyhow::ensure!(!self.privileges.is_empty(), tr::select_permission());
        Ok(self.privileges.iter().copied().collect())
    }

    pub fn change(&self) -> anyhow::Result<Change> {
        Ok(match self.page {
            Page::Schema => Change::CreateSchema {
                name: self.name.clone(),
                owner: self.owner.map(|i| self.data.roles[i].id.clone()),
                grant: match self.grantee {
                    Some(i) => Some((self.data.roles[i].id.clone(), self.checked()?)),
                    None => None,
                },
            },
            Page::NewRole => Change::CreateRole {
                name: self.name.clone(),
            },
            Page::Members => Change::Membership {
                role: self.principal(self.parent)?.clone(),
                member: self.principal(self.selected)?.clone(),
                revoke: self.revoke,
            },
            Page::Permissions => Change::Privileges {
                target: self
                    .data
                    .target
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!(tr::review_changed()))?,
                grantee: self.principal(self.selected)?.clone(),
                privileges: self.checked()?,
                revoke: self.revoke,
            },
        })
    }

    pub fn preview(&self) -> anyhow::Result<Preview> {
        let change = self.change()?;
        let sql = change.sql(self.data.dialect)?;
        let blocked = self.data.check(&change).err().map(|e| format!("{e:#}"));
        let mut warnings = Vec::new();
        if self.data.dialect.mysql() {
            warnings.push(tr::access_implicit_commit().to_owned())
        }
        if self.revoke {
            warnings.push(tr::access_inherited().to_owned())
        }
        let mut changes = vec![];
        match &change {
            Change::CreateSchema { name, owner, grant } => {
                changes.push((
                    if self.data.dialect.mysql() {
                        tr::new_database()
                    } else {
                        tr::new_schema()
                    }
                    .into(),
                    String::new(),
                    name.clone(),
                ));
                if !self.data.dialect.mysql() {
                    changes.push((
                        ddl::owner().into(),
                        String::new(),
                        owner.as_ref().unwrap_or(&self.data.current).to_string(),
                    ));
                }
                if let Some((id, privileges)) = grant {
                    changes.push((id.to_string(), String::new(), privilege_names(privileges)))
                }
            }
            Change::CreateRole { name } => {
                changes.push((ddl::role().into(), String::new(), name.clone()))
            }
            Change::Membership {
                role,
                member,
                revoke,
            } => {
                let value = role.to_string();
                let (before, after) = if *revoke {
                    (value, String::new())
                } else {
                    (String::new(), value)
                };
                changes.push((member.to_string(), before, after));
            }
            Change::Privileges {
                grantee,
                privileges,
                revoke,
                ..
            } => {
                let before = self
                    .data
                    .grants
                    .iter()
                    .filter(|g| g.grantee == *grantee)
                    .map(|g| g.privilege)
                    .collect::<BTreeSet<_>>();
                let mut after = before.clone();
                for &privilege in privileges {
                    if *revoke {
                        after.remove(&privilege);
                    } else {
                        after.insert(privilege);
                    }
                }
                changes.push((
                    grantee.to_string(),
                    privilege_names(&before),
                    privilege_names(&after),
                ));
            }
        }
        Ok(Preview {
            sql,
            blocked,
            warnings,
            changes,
            destructive: self.revoke,
        })
    }
}

fn privilege_names<'a>(items: impl IntoIterator<Item = &'a Privilege>) -> String {
    items
        .into_iter()
        .map(|p| p.sql())
        .collect::<Vec<_>>()
        .join(", ")
}

impl Dialog {
    fn edit_access(
        &mut self,
        focus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut AccessEditor),
    ) {
        if !self.editing() {
            return;
        }
        let Some(Editor::Access(editor)) = &mut self.editor else {
            return;
        };
        change(editor);
        self.rebuild(focus, w, cx);
    }
}
