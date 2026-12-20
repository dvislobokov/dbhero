//! Database error text with a byte offset in the executed SQL.

pub fn line_start(sql: &str, line: usize) -> Option<usize> {
    if line == 0 {
        return None;
    }
    std::iter::once(0)
        .chain(sql.match_indices('\n').map(|(i, _)| i + 1))
        .nth(line - 1)
}
pub fn describe(error: &anyhow::Error, sql: &str) -> (String, Option<usize>) {
    if let Some(pg) = error
        .downcast_ref::<postgres::Error>()
        .and_then(|e| e.as_db_error())
    {
        let mut message = format!("SQLSTATE {} · {}", pg.code().code(), pg.message());
        for detail in [pg.detail(), pg.hint()].into_iter().flatten() {
            message.push_str(" · ");
            message.push_str(detail);
        }
        let offset = match pg.position() {
            Some(postgres::error::ErrorPosition::Original(pos)) => {
                let char_offset = (*pos as usize).saturating_sub(1);
                Some(
                    sql.char_indices()
                        .nth(char_offset)
                        .map_or(sql.trim_end_matches(';').len(), |(i, _)| i),
                )
            }
            _ => None,
        };
        return (message, offset);
    }
    if let Some(rusqlite::Error::SqlInputError {
        msg, offset, error, ..
    }) = error.downcast_ref::<rusqlite::Error>()
    {
        return (
            format!("SQLite {} · {msg}", error.extended_code),
            usize::try_from(*offset).ok(),
        );
    }
    if let Some(mysql::Error::MySqlError(e)) = error.downcast_ref::<mysql::Error>() {
        let offset = e
            .message
            .rsplit_once(" at line ")
            .and_then(|(_, n)| n.parse().ok())
            .and_then(|n| line_start(sql, n));
        return (
            format!("SQLSTATE {} · {} · {}", e.state, e.code, e.message),
            offset,
        );
    }
    if let Some(tiberius::error::Error::Server(e)) = error.downcast_ref::<tiberius::error::Error>()
    {
        return (
            format!("SQL Server {} · {} · {}", e.code(), e.state(), e.message()),
            line_start(sql, e.line() as usize),
        );
    }
    let message = format!("{error:#}");
    let offset = parser_offset(&message, sql);
    (message, offset)
}
pub fn parser_offset(message: &str, sql: &str) -> Option<usize> {
    let (_, location) = message.rsplit_once("Line: ")?;
    let (line, column) = location.split_once(", Column: ")?;
    let start = line_start(sql, line.parse().ok()?)?;
    let column = column
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse::<usize>()
        .ok()?;
    Some(
        sql[start..]
            .char_indices()
            .nth(column.saturating_sub(1))
            .map_or(sql.len(), |(i, _)| start + i),
    )
}
