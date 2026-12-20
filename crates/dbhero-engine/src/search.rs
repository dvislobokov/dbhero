//! Prefix lookup always runs against the chosen database. Keep IDs separate
//! from display names so overloaded routines and quoted columns open correctly.
use super::{
    catalog::{Category, PAGE_SIZE},
    *,
};
use rusqlite::functions::FunctionFlags;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Table,
    View,
    Column(String),
    Routine(Category),
    RedisKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub schema: String,
    pub name: String,
    pub kind: Kind,
    pub detail: String,
    oid: Option<u32>,
}

impl Hit {
    pub fn table_index(&self, tables: &[Table]) -> Option<usize> {
        let table = self.table()?;
        tables
            .iter()
            .position(|t| t.schema == self.schema && t.name == table)
    }

    pub fn object(&self) -> Option<catalog::Object> {
        let Kind::Routine(kind) = self.kind else {
            return None;
        };
        Some(catalog::Object {
            schema: self.schema.clone(),
            kind,
            name: self.name.clone(),
            detail: self.detail.clone(),
            routine_id: self.oid,
        })
    }
    pub fn table(&self) -> Option<&str> {
        match &self.kind {
            Kind::Column(table) => Some(table),
            Kind::Table | Kind::View => Some(&self.name),
            Kind::Routine(_) | Kind::RedisKey => None,
        }
    }

    pub(super) fn from_row([schema, name, code, owner, detail, id]: [String; 6]) -> Result<Self> {
        use Category::*;
        let kind = match code.as_str() {
            "t" => Kind::Table,
            "v" => Kind::View,
            "c" => Kind::Column(owner),
            "f" => Kind::Routine(Functions),
            "p" => Kind::Routine(Procedures),
            "a" => Kind::Routine(Aggregates),
            "w" => Kind::Routine(WindowFunctions),
            "r" => Kind::RedisKey,
            _ => bail!(tr::driver_unavailable()),
        };
        let oid = if id.is_empty() {
            None
        } else {
            Some(id.parse()?)
        };
        Ok(Self {
            schema,
            name,
            kind,
            detail,
            oid,
        })
    }
}

#[derive(Debug)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub more: bool,
    pub page: usize,
}

fn pattern(prefix: &str, ms: bool) -> String {
    let mut result = String::with_capacity(prefix.len() + 1);
    for c in prefix.chars() {
        if matches!(c, '!' | '%' | '_') || (ms && c == '[') {
            result.push('!');
        }
        result.push(c);
    }
    result.push('%');
    result
}

impl Source {
    pub fn search_catalog(&self, prefix: &str, page: usize, cancel: &Cancel) -> Result<Page> {
        cancel.check()?;
        ensure!(
            !prefix.is_empty() && prefix.len() <= 1024 && !prefix.contains('\0'),
            tr::search_invalid()
        );
        let offset = i64::try_from(page.checked_mul(PAGE_SIZE).context(tr::invalid_page())?)?;
        let limit = (PAGE_SIZE + 1) as i64;
        crate::logging::operation(
            self,
            "catalog_search",
            || {
                let mut hits = match self {
                    Source::Driver(p) => p.connect()?.search(prefix, offset, cancel)?,
                    Source::Server(profile) => {
                        let ms = profile.engine == server::Engine::Ms;
                        let sql = if ms {
                            format!(
                                "{MS} ORDER BY 2,1,3,4 OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"
                            )
                        } else {
                            format!("{MYSQL} ORDER BY 2,1,3,4 LIMIT {limit} OFFSET {offset}")
                        };
                        profile
                            .search_rows(&sql, &pattern(prefix, ms), cancel)?
                            .into_iter()
                            .map(|row| {
                                let fields = row
                                    .try_into()
                                    .map_err(|_| anyhow::anyhow!(tr::driver_unavailable()))?;
                                Hit::from_row(fields)
                            })
                            .collect::<Result<Vec<_>>>()?
                    }
                    #[cfg(feature = "duckdb")]
                    Source::DuckDb(p) => duck::search(p, prefix, limit, offset, cancel)?,
                    Source::Postgres(_) => {
                        let mut client = pg::connect(self)?;
                        let _registration = pg::register(self, &client, cancel)?;
                        let mut tx = client.build_transaction().read_only(true).start()?;
                        tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
                        cancel.check()?;
                        let rows =
                            tx.query(POSTGRES, &[&pattern(prefix, false), &limit, &offset])?;
                        tx.rollback()?;
                        rows.into_iter()
                            .map(|r| {
                                Hit::from_row([
                                    r.try_get(0)?,
                                    r.try_get(1)?,
                                    r.try_get(2)?,
                                    r.try_get(3)?,
                                    r.try_get(4)?,
                                    r.try_get(5)?,
                                ])
                            })
                            .collect::<Result<Vec<_>>>()?
                    }
                    Source::Demo(_) | Source::File(_) => {
                        let db = self.sqlite()?;
                        let _registration = cancel.sqlite(&db)?;
                        // SQLite lower()/LIKE only fold ASCII. Use a connection-local
                        // predicate for identifiers such as Заказы and Übung.
                        let needle = prefix.to_lowercase();
                        db.create_scalar_function(
                            "dbhero_matches",
                            1,
                            FunctionFlags::SQLITE_UTF8
                                | FunctionFlags::SQLITE_DETERMINISTIC
                                | FunctionFlags::SQLITE_DIRECTONLY,
                            move |ctx| {
                                Ok(ctx.get::<String>(0)?.to_lowercase().starts_with(&needle))
                            },
                        )?;
                        let mut stmt = db.prepare(SQLITE)?;
                        let rows = stmt.query_map([limit, offset], |r| {
                            Ok([
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ])
                        })?;
                        rows.map(|row| Hit::from_row(row?))
                            .collect::<Result<Vec<_>>>()?
                    }
                };
                cancel.check()?;
                let more = hits.len() > PAGE_SIZE;
                hits.truncate(PAGE_SIZE);
                Ok(Page { hits, more, page })
            },
            |r| r.hits.len(),
        )
    }
}

const SQLITE:&str = "
 SELECT 'main',s.name,CASE s.type WHEN 'view' THEN 'v' ELSE 't' END,'','',''
 FROM sqlite_schema AS s WHERE s.type IN ('table','view')
 AND s.name NOT GLOB 'sqlite_*' AND dbhero_matches(s.name)
 UNION ALL
 SELECT 'main',c.name,'c',s.name,coalesce(c.type,''),''
 FROM sqlite_schema AS s JOIN pragma_table_xinfo(s.name) AS c
 WHERE s.type IN ('table','view') AND s.name NOT GLOB 'sqlite_*' AND c.hidden<>1 AND dbhero_matches(c.name)
 UNION ALL
 SELECT 'main',name||'('||CASE WHEN narg=-1 THEN '…' ELSE narg END||')',
 CASE type WHEN 's' THEN 'f' ELSE type END,'',enc,''
 FROM pragma_function_list WHERE type IN ('s','a','w') AND dbhero_matches(name)
 ORDER BY 2 COLLATE NOCASE,3,4,5 LIMIT ?1 OFFSET ?2";

const POSTGRES:&str = "
 WITH allowed AS (
    SELECT oid,nspname::text AS ns FROM pg_namespace
    WHERE (nspname !~ '^pg_' OR nspname='pg_catalog') AND has_schema_privilege(oid,'USAGE')
 )
 SELECT n.ns,c.relname::text,CASE WHEN c.relkind IN ('v','m') THEN 'v' ELSE 't' END,''::text,''::text,''::text
 FROM pg_class c JOIN allowed n ON n.oid=c.relnamespace
 WHERE c.relkind IN ('r','p','v','m','f') AND c.relname::text ILIKE $1 ESCAPE '!'
 AND has_table_privilege(c.oid,'SELECT')
 UNION ALL
 SELECT n.ns,a.attname::text,'c',c.relname::text,format_type(a.atttypid,a.atttypmod),''
 FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN allowed n ON n.oid=c.relnamespace
 WHERE c.relkind IN ('r','p','v','m','f') AND a.attnum>0 AND NOT a.attisdropped
 AND a.attname::text ILIKE $1 ESCAPE '!' AND has_table_privilege(c.oid,'SELECT')
 UNION ALL
 SELECT n.ns,p.proname||'('||pg_get_function_identity_arguments(p.oid)||')',p.prokind::text,'',
 coalesce(pg_get_function_result(p.oid),'PROCEDURE'),p.oid::text
 FROM pg_proc p JOIN allowed n ON n.oid=p.pronamespace
 WHERE p.proname::text ILIKE $1 ESCAPE '!' AND has_function_privilege(p.oid,'EXECUTE')
 ORDER BY 2,1,3,4,6 LIMIT $2 OFFSET $3";

const MS:&str = "
 SELECT s.name,o.name,CASE WHEN o.type='V' THEN 'v' ELSE 't' END,N'',N'',N''
 FROM sys.objects o JOIN sys.schemas s ON s.schema_id=o.schema_id
 WHERE o.type IN ('U','V') AND o.is_ms_shipped=0 AND LOWER(o.name) LIKE LOWER(@P1) ESCAPE '!'
 AND HAS_PERMS_BY_NAME(QUOTENAME(s.name)+'.'+QUOTENAME(o.name),'OBJECT','SELECT')=1
 UNION ALL
 SELECT s.name,c.name,'c',o.name,TYPE_NAME(c.user_type_id),N''
 FROM sys.columns c JOIN sys.objects o ON c.object_id=o.object_id JOIN sys.schemas s ON s.schema_id=o.schema_id
 WHERE o.type IN ('U','V') AND o.is_ms_shipped=0 AND LOWER(c.name) LIKE LOWER(@P1) ESCAPE '!'
 AND HAS_PERMS_BY_NAME(QUOTENAME(s.name)+'.'+QUOTENAME(o.name),'OBJECT','SELECT')=1
 UNION ALL
 SELECT s.name,o.name,CASE WHEN o.type IN ('P','PC') THEN 'p' ELSE 'f' END,N'',o.type_desc,N''
 FROM sys.objects o JOIN sys.schemas s ON s.schema_id=o.schema_id
 WHERE o.type IN ('FN','TF','IF','FS','FT','P','PC') AND o.is_ms_shipped=0
 AND LOWER(o.name) LIKE LOWER(@P1) ESCAPE '!'";

const MYSQL:&str = "
 SELECT TABLE_SCHEMA,TABLE_NAME,CASE WHEN TABLE_TYPE='VIEW' THEN 'v' ELSE 't' END,'','',''
 FROM information_schema.TABLES WHERE TABLE_SCHEMA=DATABASE()
 AND TABLE_TYPE IN ('BASE TABLE','VIEW','SYSTEM VERSIONED') AND LOWER(TABLE_NAME) LIKE LOWER(?) ESCAPE '!'
 UNION ALL
 SELECT TABLE_SCHEMA,COLUMN_NAME,'c',TABLE_NAME,COLUMN_TYPE,''
 FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() AND LOWER(COLUMN_NAME) LIKE LOWER(?) ESCAPE '!'
 UNION ALL
 SELECT ROUTINE_SCHEMA,ROUTINE_NAME,CASE ROUTINE_TYPE WHEN 'FUNCTION' THEN 'f' ELSE 'p' END,'',coalesce(DTD_IDENTIFIER,''),''
 FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=DATABASE() AND LOWER(ROUTINE_NAME) LIKE LOWER(?) ESCAPE '!'";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_reads_unopened_objects_and_queries_literal_prefixes() -> Result<()> {
        let source = Source::demo();
        let db = source.sqlite_for_write()?;
        db.execute_batch(
            "CREATE TABLE \"%[_!Город\"(\"ЗаКаз\" TEXT); CREATE TABLE flat(another INTEGER);",
        )?;
        let find = |q: &str| source.search_catalog(q, 0, &Cancel::default());
        let literal = find("%[_!")?;
        assert_eq!(literal.hits.len(), 1);
        assert_eq!(literal.hits[0].name, "%[_!Город");
        let cols = find("заК")?;
        assert!(
            cols.hits
                .iter()
                .any(|h| h.name == "ЗаКаз" && h.table() == Some("%[_!Город"))
        );
        let customers = find("CusToM")?;
        assert!(
            customers
                .hits
                .iter()
                .any(|h| h.kind == Kind::Table && h.name == "customers")
        );
        assert!(
            customers
                .hits
                .iter()
                .any(|h| h.kind == Kind::Column("orders".into()) && h.name == "customer_id")
        );
        assert!(
            find("UPPE")?
                .hits
                .iter()
                .any(|h| h.object().is_some_and(|o| o.kind == Category::Functions))
        );
        assert!(find("' OR 1=1 --")?.hits.is_empty());
        assert_eq!(pattern("a!%_[", true), "a!!!%!_![%");
        assert_eq!(pattern("a!%_[", false), "a!!!%!_[%");
        Ok(())
    }

    #[test]
    fn search_pages_in_a_ten_thousand_table_catalog() -> Result<()> {
        use std::{fmt::Write, time::Instant};
        let source = Source::demo();
        let db = source.sqlite_for_write()?;
        let mut ddl = String::from("BEGIN;");
        for i in 0..10_000 {
            write!(
                ddl,
                "CREATE TABLE batch_{i:05}(key_{i:05} INTEGER, value TEXT);"
            )?;
        }
        ddl.push_str("COMMIT;");
        db.execute_batch(&ddl)?;
        let start = Instant::now();
        let catalog = source.catalog()?;
        let tree = start.elapsed();
        assert_eq!(catalog.tables.len(), 10_005);
        assert!(
            catalog
                .tables
                .iter()
                .all(|t| !t.loaded && t.groups.is_empty())
        );
        let cancel = Cancel::default();
        let start = Instant::now();
        let first = source.search_catalog("key_", 0, &cancel)?;
        let first_time = start.elapsed();
        let start = Instant::now();
        let last = source.search_catalog("key_", 9999 / PAGE_SIZE, &cancel)?;
        let last_time = start.elapsed();
        eprintln!(
            "SQLite 10000 tables, catalog {tree:?}, first search page {first_time:?}, last page {last_time:?}"
        );
        assert_eq!(first.hits[0].name, "key_00000");
        assert_eq!(first.hits.len(), PAGE_SIZE);
        assert!(first.more && !last.more);
        let hit = last.hits.last().unwrap();
        assert_eq!(hit.name, "key_09999");
        let index = hit.table_index(&catalog.tables).unwrap();
        assert_eq!(catalog.tables[index].name, "batch_09999");
        Ok(())
    }

    #[test]
    fn prefix_pages_are_stable_bounded_and_cancelable() -> Result<()> {
        let source = Source::demo();
        let db = source.sqlite_for_write()?;
        for i in 0..(PAGE_SIZE + 1) {
            db.execute_batch(&format!("CREATE TABLE sample_{i:03}(key INTEGER)"))?;
        }
        let cancel = Cancel::default();
        let first = source.search_catalog("sample_", 0, &cancel)?;
        assert_eq!(first.hits.len(), PAGE_SIZE);
        assert!(first.more);
        assert_eq!(first.hits[0].name, "sample_000");
        let second = source.search_catalog("sample_", 1, &cancel)?;
        assert_eq!(second.hits.len(), 1);
        assert_eq!(second.hits[0].name, "sample_064");
        assert!(!second.more);
        assert!(
            source
                .search_catalog("sample_", usize::MAX, &cancel)
                .is_err()
        );
        cancel.request();
        assert!(source.search_catalog("sample_", 0, &cancel).is_err());
        Ok(())
    }
}
