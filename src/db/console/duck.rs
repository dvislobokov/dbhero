use super::*;
use crate::db::duck::{cells, has_statement};

pub(super) fn run(
    db: &duckdb::Connection,
    read: &Read,
    cancel: &Cancel,
    out: &mut Results,
) -> Result<()> {
    if !has_statement(&read.sql) {
        return Ok(());
    }
    let interrupt = db.interrupt_handle();
    let _registration = cancel.register(move || interrupt.interrupt())?;
    // Preparing runs every statement but the last and hands that one back.
    let mut statement = db.prepare(&read.sql)?;
    let changed = statement.execute([])?;
    cancel.check()?;
    let names = statement.column_names();
    let count = names.len();
    if count == 0 {
        if changed > 0 {
            out.affected(changed as u64);
        }
        return Ok(());
    }
    let mut rows = statement.raw_query();
    let mut head = Vec::new();
    while head.len() < 2
        && let Some(row) = rows.next()?
    {
        head.push(cells(row, count)?);
    }
    if names.len() == 1 && head.is_empty() && names[0] == "Success" {
        // DDL reports only an empty status column.
        return Ok(());
    }
    // DML returns its row count as a single "Count" row.
    if names.len() == 1
        && names[0] == "Count"
        && head.len() == 1
        && head[0][0].text == changed.to_string()
    {
        out.affected(changed as u64);
        return Ok(());
    }
    out.columns(names)?;
    for row in head {
        out.row(row)?;
    }
    while let Some(row) = rows.next()? {
        cancel.check()?;
        out.row(cells(row, count)?)?;
    }
    Ok(())
}
