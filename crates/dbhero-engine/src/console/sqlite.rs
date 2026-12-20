use super::*;
use rusqlite::fallible_iterator::FallibleIterator;

pub(super) fn open(source: &Source) -> Result<Connection> {
    match source.sqlite_for_write() {
        Ok(conn) => Ok(conn),
        // A file on read-only media must still be queryable.
        Err(err) if matches!(source, Source::File(_)) => source.sqlite().map_err(|_| err),
        Err(err) => Err(err),
    }
}

pub(super) fn run(db: &Connection, read: &Read, cancel: &Cancel, out: &mut Results) -> Result<()> {
    let interrupt = db.get_interrupt_handle();
    let _registration = cancel.register(move || interrupt.interrupt())?;
    let stop = cancel.clone();
    db.progress_handler(2000, Some(move || stop.requested()));
    // SQLite's own parser knows the semicolons inside a trigger body.
    let mut batch = rusqlite::Batch::new(db, &read.sql);
    while let Some(mut statement) = batch.next()? {
        cancel.check()?;
        let count = statement.column_count();
        if count == 0 {
            let before = db.total_changes();
            statement.execute([])?;
            if db.total_changes() != before {
                out.affected(db.changes());
            }
            continue;
        }
        out.columns(
            statement
                .column_names()
                .into_iter()
                .map(String::from)
                .collect(),
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            cancel.check()?;
            out.row(sqlite_cells(row, count)?)?;
        }
    }
    Ok(())
}
