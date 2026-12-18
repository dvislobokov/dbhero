use super::*;
use rusqlite::{TransactionBehavior, params_from_iter, types::Value};

pub(super) fn apply(source: &Source, plan: &Plan) -> Result<()> {
    let t = &plan.target;
    ensure!(t.schema == "main", tr::edit_refresh());
    Namespace::fixed(source.label(), "main".into()).check(&plan.request)?;
    let mut conn = source.sqlite_for_write()?;
    let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let table:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND name=? AND type='table')",[&t.name],|r|r.get(0))?;
    ensure!(table, tr::editable_only());
    {
        let mut info =
            tx.prepare("SELECT name,pk,type,hidden FROM pragma_table_xinfo(?) ORDER BY cid")?;
        let mut rows = info.query([&t.name])?;
        let mut cols = vec![];
        let mut keys = vec![];
        while let Some(row) = rows.next()? {
            let field = t.fields.get(cols.len()).context(tr::edit_refresh())?;
            ensure!(
                row.get::<_, String>(2)? == field.ty
                    && (row.get::<_, i64>(3)? != 0) == field.generated,
                tr::edit_refresh()
            );
            let col: String = row.get(0)?;
            let pk: i64 = row.get(1)?;
            if pk > 0 {
                keys.push((pk, col.clone()));
            }
            cols.push(col);
        }
        keys.sort();
        t.check_shape(&cols, &keys.into_iter().map(|(_, n)| n).collect::<Vec<_>>())?;
    }
    plan.run(&mut tx)?;
    tx.commit()?;
    Ok(())
}

fn values(sql: &Sql) -> Result<Vec<Value>> {
    sql.args
        .iter()
        .map(|cell| {
            Ok(match cell.kind {
                Kind::Null => Value::Null,
                Kind::Text | Kind::Document => Value::Text(cell.text.clone()),
                Kind::Bool => Value::Integer(i64::from(cell.text == "t")),
                Kind::Number => match cell.parse::<i64>() {
                    Ok(n) => Value::Integer(n),
                    Err(_) => Value::Real(cell.parse()?),
                },
                Kind::Binary => Value::Blob(bytes(cell)?),
            })
        })
        .collect()
}
impl Transaction for rusqlite::Transaction<'_> {
    fn compare(&mut self, sql: &Sql, original: &[Cell]) -> Result<bool> {
        let mut stmt = self.prepare(&sql.sql)?;
        if stmt.column_count() != original.len() {
            return Ok(false);
        }
        let mut rows = stmt.query(params_from_iter(values(sql)?))?;
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        for (i, old) in original.iter().enumerate() {
            let same = match row.get_ref(i)? {
                ValueRef::Null => old.kind == Kind::Null,
                ValueRef::Integer(n) => old.kind == Kind::Number && old.text == n.to_string(),
                ValueRef::Real(n) => old.kind == Kind::Number && old.text == n.to_string(),
                ValueRef::Text(s) => old.kind == Kind::Text && old.text.as_bytes() == s,
                ValueRef::Blob(b) => old.kind == Kind::Binary && bytes(old)? == b,
            };
            if !same {
                return Ok(false);
            }
        }
        ensure!(rows.next()?.is_none(), tr::edit_ambiguous());
        Ok(true)
    }
    fn write(&mut self, sql: &Sql) -> Result<u64> {
        Ok(self.execute(&sql.sql, params_from_iter(values(sql)?))? as u64)
    }
}
