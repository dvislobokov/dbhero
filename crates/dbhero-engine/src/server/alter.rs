//! Server-specific catalog queries share a single writable connection with
//! the final definition check and DDL. SQL commands come only from Script.
use super::{Engine, Profile, create, maria, mssql};
use crate::{
    alter::{Column, Index, Script, Snapshot, literal, msg},
    diagram::TableId,
};
use anyhow::{Context, Result, ensure};

mod ms;
mod my;

impl Profile {
    pub(crate) fn load_alter(&self, id: &TableId) -> Result<Snapshot> {
        match self.engine {
            Engine::Ms => ms::read(self, &mut mssql::Session::for_create(self)?, id),
            Engine::Mysql | Engine::Maria => {
                let (mut conn, version) = self.mysql_ddl_session()?;
                my::read(self, &mut conn, id, version)
            }
        }
    }

    pub(crate) fn apply_alter(&self, old: &Snapshot, script: &Script) -> Result<()> {
        ensure!(self.engine.dialect() == old.dialect, msg::stale());
        match self.engine {
            Engine::Ms => ms::apply(self, old, script),
            Engine::Mysql | Engine::Maria => my::apply(self, old, script),
        }
    }
}

// Both catalogs return one ordered row per index column, followed by
// dialect-specific details to include in the optimistic comparison.
fn indexes(snapshot: &mut Snapshot, rows: Vec<Vec<String>>) {
    for row in rows {
        if snapshot.indexes.last().is_none_or(|i| i.name != row[0]) {
            snapshot.indexes.push(Index {
                name: row[0].clone(),
                unique: row[2] == "1",
                can_drop: row[3] == "1",
                ..Default::default()
            });
        }
        if let Some(index) = snapshot.indexes.last_mut() {
            index.columns.push(row[1].clone());
        }
        if row[4] == "1" {
            if let Some(c) = snapshot.columns.iter_mut().find(|c| c.name == row[1]) {
                c.primary = true;
            }
            match &mut snapshot.primary_key {
                Some((_, columns)) => columns.push(row[1].clone()),
                slot => *slot = Some((row[0].clone(), vec![row[1].clone()])),
            }
        }
        snapshot.revision.extend(row.into_iter().skip(5));
    }
}
