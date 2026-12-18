use super::{Engine, Profile};
use crate::db::access::{Change, Snapshot, Target, changed};
use anyhow::{Result, ensure};

mod ms;
mod mysql;

impl Profile {
    pub(in crate::db) fn access_options(&self, target: Option<&Target>) -> Result<Snapshot> {
        match self.engine {
            Engine::Ms => ms::load(self, target),
            Engine::Mysql | Engine::Maria => mysql::load(self, target),
        }
    }

    pub(in crate::db) fn apply_access(&self, change: &Change, statements: &[String]) -> Result<()> {
        ensure!(
            change.statements(self.engine.dialect())? == statements,
            changed()
        );
        match self.engine {
            Engine::Ms => ms::apply(self, change, statements),
            Engine::Mysql | Engine::Maria => mysql::apply(self, change, statements),
        }
    }
}
