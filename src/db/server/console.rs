use super::*;
use crate::{
    db::console::{Results, Status},
    editor::context,
};
use mysql::prelude::Queryable;

pub(in crate::db) struct Console {
    profile: Arc<Profile>,
    connection: Session,
    closed: bool,
}

impl Console {
    pub(in crate::db) fn open(profile: &Arc<Profile>) -> Result<(Self, Namespace)> {
        let mut connection = if profile.engine == Engine::Ms {
            Session::Ms(mssql::Session::open(profile, false)?)
        } else {
            Session::My(maria::connect(profile)?)
        };
        let namespace = connection.namespace()?;
        ensure!(
            namespace.database == profile.options.database,
            tr::context_changed()
        );
        Ok((
            Self {
                profile: profile.clone(),
                connection,
                closed: false,
            },
            namespace,
        ))
    }
    pub(in crate::db) fn closed(&self) -> bool {
        self.closed
    }

    pub(in crate::db) fn run(
        &mut self,
        read: &Read,
        cancel: &Cancel,
        out: &mut Results,
        status: &mut Status,
    ) -> Result<()> {
        let sql = &read.sql;
        let dialect = self.profile.engine.dialect();
        let result = match &mut self.connection {
            Session::Ms(client) => client.batch(sql, cancel, out),
            Session::My(client) => {
                let _registration = maria::register(&self.profile, client, cancel)?;
                mysql_batch(client, sql, cancel, out)
            }
        };
        if let Err(error) = &result {
            self.closed = match &self.connection {
                Session::Ms(client) => !client.usable_after(error),
                Session::My(_) => error
                    .downcast_ref::<mysql::Error>()
                    .is_some_and(mysql::Error::is_connectivity_error),
            };
        }
        if result.is_ok() {
            status.observe(sql, dialect);
        }
        if let Session::Ms(client) = &self.connection
            && let Some(open) = client.in_transaction()
        {
            status.transaction = open;
        }
        result?;
        if status.showplan.is_none()
            && context::tokenize(sql, 0, dialect, true)
                .is_some_and(|tokens| tokens.iter().any(|t| t.key == "USE"))
        {
            status.namespace = self.connection.namespace()?;
            out.namespace = status.namespace.clone();
        }
        Ok(())
    }

    pub(in crate::db) fn plan(
        &mut self,
        read: &Read,
        analyze: bool,
        cancel: &Cancel,
        status: &mut Status,
    ) -> Result<Vec<String>> {
        let Session::Ms(client) = &mut self.connection else {
            bail!(tr::driver_unavailable())
        };
        let sql = read.text();
        let tokens = context::tokenize(sql, 0, Dialect::Ms, true).unwrap_or_default();
        ensure!(
            status.showplan.is_none()
                && context::batches(sql, Dialect::Ms).len() == 1
                && !tokens
                    .iter()
                    .any(|t| context::showplan_name(&t.key).is_some()),
            tr::ms_plan_directive()
        );
        cancel.check()?;
        let option = if analyze {
            "STATISTICS XML"
        } else {
            "SHOWPLAN_XML"
        };
        // ON and OFF each need their own batch. If cleanup cannot be
        // confirmed, the session is not safe for another user command.
        if let Err(error) = client.command(&format!("SET {option} ON")) {
            self.closed = !client.usable_after(&error);
            return Err(error);
        }
        let mut sink = Plans::default();
        let result = match client.batch(sql, cancel, &mut sink) {
            Err(error) if !client.usable_after(&error) => {
                self.closed = true;
                return Err(error);
            }
            result => result,
        };
        let reset = client.command(&format!("SET {option} OFF"));
        self.closed = reset.is_err();
        if analyze && result.is_ok() {
            status.observe(sql, Dialect::Ms);
        }
        if let Some(open) = client.in_transaction() {
            status.transaction = open;
        }
        result?;
        reset?;
        ensure!(!sink.plans.is_empty(), tr::ms_no_plan());
        Ok(sink.plans)
    }
}

fn mysql_batch(
    client: &mut mysql::Conn,
    sql: &str,
    cancel: &Cancel,
    out: &mut Results,
) -> Result<()> {
    let mut result = client.query_iter(sql)?;
    while let Some(set) = result.iter() {
        let columns = set.columns().as_ref().to_vec();
        if columns.is_empty() {
            out.affected(set.affected_rows());
        } else {
            out.columns(columns.iter().map(|c| c.name_str().into_owned()).collect())?;
            out.temporal_columns(maria::types(&columns));
        }
        for row in set {
            cancel.check()?;
            let cells = row?
                .unwrap()
                .into_iter()
                .zip(&columns)
                .map(|(value, col)| maria::cell(value, col))
                .collect();
            out.row(cells)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Plans {
    xml: bool,
    plans: Vec<String>,
}
impl RowSink for Plans {
    fn columns(&mut self, names: Vec<String>) -> Result<()> {
        self.xml = names.len() == 1 && names[0].to_ascii_lowercase().contains("xml showplan");
        Ok(())
    }
    fn row(&mut self, mut cells: Vec<Cell>) -> Result<()> {
        if self.xml
            && let Some(cell) = cells.pop()
            && cell.text.contains("<ShowPlanXML")
        {
            self.plans.push(cell.text);
        }
        Ok(())
    }
}
