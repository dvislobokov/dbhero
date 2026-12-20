use super::*;
use ::postgres::types::{Format, IsNull, ToSql, Type};
use bytes::BytesMut;

pub(super) fn apply(source: &Source, plan: &Plan) -> Result<()> {
    let t = &plan.target;
    let mut conn = pg::connect(source)?;
    let mut tx = conn.build_transaction().read_only(false).start()?;
    pg::namespace(&mut tx, None)?.check(&plan.request)?;
    tx.batch_execute("SET LOCAL lock_timeout='5s'")?;
    tx.batch_execute(&format!("LOCK TABLE {} IN ROW EXCLUSIVE MODE", t.qualified))?;
    let mut cols = vec![];
    let mut keys = vec![];
    for row in tx.query(
        "SELECT a.attname, pg_catalog.array_position(k.conkey,a.attnum), a.attgenerated <> '' OR a.attidentity = 'a'
         FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
         JOIN pg_catalog.pg_attribute a ON a.attrelid=c.oid
         LEFT JOIN pg_catalog.pg_constraint k ON k.conrelid=c.oid AND k.contype='p'
         WHERE n.nspname=$1 AND c.relname=$2 AND c.relkind IN ('r','p')
           AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",
        &[&t.schema,&t.name])?{
        let col:String=row.try_get(0)?;
        if let Some(pk)=row.try_get::<_,Option<i32>>(1)? {keys.push((pk,col.clone()));}
        ensure!(t.fields.get(cols.len()).is_some_and(|f|Some(f.generated)==row.try_get::<_,bool>(2).ok()),tr::edit_refresh());
        cols.push(col);
    }
    keys.sort();
    t.check_shape(&cols, &keys.into_iter().map(|(_, n)| n).collect::<Vec<_>>())?;
    plan.run(&mut tx)?;
    if let Err(e) = tx.commit() {
        if e.as_db_error().is_some() {
            return Err(e.into());
        }
        return Err(anyhow::Error::new(e).context(Unconfirmed));
    }
    Ok(())
}

// The server infers parameter types from the target columns. Text format
// preserves exact decimal, timestamp, enum and array representations.
struct Param<'a>(&'a Cell);
impl std::fmt::Debug for Param<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Param")
    }
}
impl ToSql for Param<'_> {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn std::error::Error + Send + Sync>> {
        if self.0.kind == Kind::Null {
            return Ok(IsNull::Yes);
        }
        if self.0.kind == Kind::Binary {
            out.extend_from_slice(&bytes(self.0)?);
        } else {
            out.extend_from_slice(self.0.text.as_bytes());
        }
        Ok(IsNull::No)
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    fn encode_format(&self, _: &Type) -> Format {
        if self.0.kind == Kind::Binary {
            Format::Binary
        } else {
            Format::Text
        }
    }
    ::postgres::types::to_sql_checked!();
}
impl Transaction for ::postgres::Transaction<'_> {
    fn compare(&mut self, sql: &Sql, original: &[Cell]) -> Result<bool> {
        let args: Vec<_> = sql.args.iter().map(Param).collect();
        let args: Vec<_> = args.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let rows = self.query(&sql.sql, &args)?;
        ensure!(rows.len() <= 1, tr::edit_ambiguous());
        if rows.len() != 1 || rows[0].len() != original.len() {
            return Ok(false);
        }
        for (i, old) in original.iter().enumerate() {
            let expected = (old.kind != Kind::Null).then_some(old.text.as_str());
            if rows[0].try_get::<_, Option<&str>>(i)? != expected {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn write(&mut self, sql: &Sql) -> Result<u64> {
        let args: Vec<_> = sql.args.iter().map(Param).collect();
        let args: Vec<_> = args.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        Ok(self.execute(&sql.sql, &args)?)
    }
}
