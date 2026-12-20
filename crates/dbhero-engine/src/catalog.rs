use super::*;
use dbhero_core::i18n as tr;

pub const PAGE_SIZE: usize = 64;

pub fn kinds(dialect: dbhero_core::Dialect) -> &'static [Category] {
    use dbhero_core::Dialect::*;
    match dialect {
        Pg => PG,
        Maria => MARIA,
        Mysql => MYSQL,
        Ms => MS,
        ClickHouse => CLICKHOUSE,
        Cassandra => CASSANDRA,
        Mongo => &[],
        Redis => &[Category::RedisKeys],
        Sqlite => SQLITE,
        DuckDb => DUCKDB,
    }
}
#[derive(Clone, Copy, Hash, Eq, PartialEq, Debug)]
pub enum Category {
    Functions,
    Procedures,
    Aggregates,
    WindowFunctions,
    Types,
    Domains,
    Sequences,
    Operators,
    Collations,
    Extensions,
    AccessMethods,
    Casts,
    Languages,
    Roles,
    Tablespaces,
    Modules,
    Storage,
    Synonyms,
    Events,
    RedisKeys,
}
use Category::*;
pub const PG: &[Category] = &[
    Functions,
    Procedures,
    Aggregates,
    WindowFunctions,
    Types,
    Domains,
    Sequences,
    Operators,
    Collations,
];
pub const PG_DATABASE: &[Category] = &[AccessMethods, Casts, Extensions, Languages];
pub const PG_SERVER: &[Category] = &[Roles, Tablespaces];
pub const SQLITE: &[Category] = &[
    Functions,
    Aggregates,
    WindowFunctions,
    Storage,
    Collations,
    Modules,
];
pub const DUCKDB: &[Category] = &[Functions, Aggregates, WindowFunctions, Types, Sequences];
pub const MS: &[Category] = &[Functions, Procedures, Types, Sequences, Synonyms];
pub const MYSQL: &[Category] = &[Functions, Procedures, Events];
pub const MARIA: &[Category] = &[Functions, Procedures, Events, Sequences];
pub const CLICKHOUSE: &[Category] = &[Functions, Aggregates, Types];
pub const CASSANDRA: &[Category] = &[Types, Functions, Aggregates];
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Functions => tr::functions(),
            Procedures => tr::procedures(),
            Aggregates => tr::aggregates(),
            WindowFunctions => tr::window_functions(),
            Types => tr::types(),
            Domains => tr::domains(),
            Sequences => tr::sequences(),
            Operators => tr::operators(),
            Collations => tr::collations(),
            Extensions => tr::extensions(),
            AccessMethods => tr::access_methods(),
            Casts => tr::casts(),
            Languages => tr::pg_languages(),
            Roles => tr::roles(),
            Tablespaces => tr::tablespaces(),
            Modules => tr::modules(),
            Storage => tr::storage_classes(),
            Events => tr::db_events(),
            Synonyms => tr::synonyms(),
            RedisKeys => tr::keys(),
        }
    }
}

#[derive(Default)]
pub struct Entries {
    pub items: Vec<(String, String)>,
    routine_ids: Vec<u32>,
    pub more: bool,
    pub page: usize,
}

impl Category {
    // Translate only metadata produced by our catalog queries, never object names.
    pub fn detail(self, value: &str) -> String {
        match (self, value) {
            (Roles, "Login") => tr::login_role().into(),
            (Roles, "Group") => tr::group_role().into(),
            (Casts, "Implicit") => tr::cast_implicit().into(),
            (Casts, "Assignment") => tr::cast_assignment().into(),
            (Casts, "Explicit") => tr::cast_explicit().into(),
            (Modules, "Virtual table") => tr::virtual_table().into(),
            (Collations, "String comparison") => tr::string_comparison().into(),
            (Storage, "No value") => tr::null_value().into(),
            (Storage, "Integer") => tr::integer().into(),
            (Storage, "Real") => tr::real().into(),
            (Storage, "Text") => tr::text().into(),
            (Storage, "Bytes") => tr::bytes().into(),
            (Sequences, _) if let Some((ty, n)) = value.rsplit_once(" · step ") => {
                format!("{ty} · {} {n}", tr::step())
            }
            (Functions | Aggregates | WindowFunctions, _)
                if let Some((enc, tag)) = value.rsplit_once(" · ")
                    && matches!(tag, "extension" | "built-in") =>
            {
                format!(
                    "{enc} · {}",
                    if tag == "extension" {
                        tr::extension_hint()
                    } else {
                        tr::builtin()
                    }
                )
            }
            _ => value.to_owned(),
        }
    }
}
impl Source {
    #[cfg(any(test, feature = "test-support"))]
    pub fn objects(&self, schema: &str, kind: Category, page: usize) -> Result<Entries> {
        self.objects_cancel(schema, kind, page, &Cancel::default())
    }
    pub fn objects_cancel(
        &self,
        schema: &str,
        kind: Category,
        page: usize,
        cancel: &Cancel,
    ) -> Result<Entries> {
        cancel.check()?;
        crate::logging::operation(
            self,
            "objects",
            || {
                let offset = page.checked_mul(PAGE_SIZE).context(tr::invalid_page())? as i64;
                let mut routine_ids = Vec::new();
                let mut items = if let Self::Server(p) = self {
                    p.objects(schema, kind, offset, cancel)?
                } else if let Self::Driver(p) = self {
                    p.connect()?.objects(schema, kind, offset, cancel)?
                } else if self.pg() {
                    postgres_items(self, schema, kind, offset, &mut routine_ids, cancel)?
                } else {
                    #[cfg(feature = "duckdb")]
                    let items = match self {
                        Self::DuckDb(p) => Some(duck::items(p, schema, kind, offset, cancel)?),
                        _ => None,
                    };
                    #[cfg(not(feature = "duckdb"))]
                    let items: Option<Vec<(String, String)>> = None;
                    match items {
                        Some(items) => items,
                        None => sqlite_items(self, kind, offset, cancel)?,
                    }
                };
                let more = items.len() > PAGE_SIZE;
                items.truncate(PAGE_SIZE);
                routine_ids.truncate(PAGE_SIZE);
                Ok(Entries {
                    items,
                    routine_ids,
                    more,
                    page,
                })
            },
            |v| v.items.len(),
        )
    }
}

fn postgres_items(
    source: &Source,
    schema: &str,
    kind: Category,
    offset: i64,
    routine_ids: &mut Vec<u32>,
    cancel: &Cancel,
) -> Result<Vec<(String, String)>> {
    let query = postgres_query(kind)?;
    let mut client = pg::connect(source)?;
    let _guard = pg::register(source, &client, cancel)?;
    let mut tx = client.build_transaction().read_only(true).start()?;
    tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
    let limit = (PAGE_SIZE + 1) as i64;
    let rows = if PG_DATABASE.contains(&kind) || PG_SERVER.contains(&kind) {
        tx.query(&format!("{query} LIMIT $1 OFFSET $2"), &[&limit, &offset])?
    } else {
        let ns = pg_namespace(&mut tx, schema)?;
        tx.query(
            &format!("{query} LIMIT $2 OFFSET $3"),
            &[&ns, &limit, &offset],
        )?
    };
    tx.rollback()?;
    if matches!(kind, Functions | Procedures | WindowFunctions | Aggregates) {
        for row in &rows {
            routine_ids.push(row.try_get(2)?);
        }
    }
    rows.into_iter()
        .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
        .collect()
}

fn pg_namespace(tx: &mut postgres::Transaction<'_>, schema: &str) -> Result<u32> {
    Ok(tx
        .query_one(
            "SELECT oid FROM pg_namespace WHERE nspname=$1 AND has_schema_privilege(oid,'USAGE')",
            &[&schema],
        )?
        .try_get(0)?)
}

// Use exactly the same predicates as the paged lists. PostgreSQL can omit the
// projection (including routine signatures) for a count over an unordered query.
pub type Counts = std::collections::HashMap<Category, usize>;
impl Source {
    #[cfg(test)]
    pub fn pg_counts(&self, schema: Option<&str>, kinds: &[Category]) -> Result<Counts> {
        self.pg_counts_cancel(schema, kinds, &Cancel::default())
    }
    pub fn pg_counts_cancel(
        &self,
        schema: Option<&str>,
        kinds: &[Category],
        cancel: &Cancel,
    ) -> Result<Counts> {
        cancel.check()?;
        crate::logging::operation(
            self,
            "catalog_counts",
            || {
                let queries = kinds
                    .iter()
                    .map(|&kind| -> Result<String> {
                        let sql = postgres_query(kind)?;
                        let body = sql
                            .rsplit_once(" ORDER BY ")
                            .map_or(sql.as_str(), |(s, _)| s);
                        Ok(format!("(SELECT count(*) FROM ({body}) objects)"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let sql = format!("SELECT {}", queries.join(","));
                let mut client = pg::connect(self)?;
                let _guard = pg::register(self, &client, cancel)?;
                let mut tx = client.build_transaction().read_only(true).start()?;
                tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
                let row = if let Some(schema) = schema {
                    let oid = pg_namespace(&mut tx, schema)?;
                    tx.query_one(&sql, &[&oid])?
                } else {
                    tx.query_one(&sql, &[])?
                };
                tx.rollback()?;
                kinds
                    .iter()
                    .enumerate()
                    .map(|(i, &kind)| Ok((kind, row.try_get::<_, i64>(i)? as usize)))
                    .collect()
            },
            Counts::len,
        )
    }
}

fn postgres_query(kind: Category) -> Result<String> {
    Ok(match kind {
        Functions|Procedures|Aggregates|WindowFunctions=>{
            let code=match kind{Functions=>"f",Procedures=>"p",Aggregates=>"a",_=>"w"};
            format!("SELECT p.proname||'('||pg_get_function_identity_arguments(p.oid)||')',
                COALESCE(pg_get_function_result(p.oid),'PROCEDURE')||' · '||l.lanname,p.oid
                FROM pg_proc p JOIN pg_language l ON l.oid=p.prolang
                WHERE p.pronamespace=$1 AND p.prokind='{code}' AND has_function_privilege(p.oid,'EXECUTE')
                ORDER BY p.proname,p.oid")
        }
        Types=> "SELECT t.typname, CASE t.typtype
                WHEN 'e' THEN 'enum' WHEN 'c' THEN 'composite' WHEN 'r' THEN 'range'
                WHEN 'm' THEN 'multirange' WHEN 'p' THEN 'pseudo' ELSE 'base' END
                FROM pg_type t LEFT JOIN pg_class c ON c.oid=t.typrelid
                WHERE t.typnamespace=$1 AND t.typtype<>'d' AND (t.typrelid=0 OR c.relkind='c')
                  AND NOT EXISTS (SELECT 1 FROM pg_type base WHERE base.oid=t.typelem AND base.typarray=t.oid)
                  AND has_type_privilege(t.oid,'USAGE') ORDER BY t.typname,t.oid".into(),
        Domains=>"SELECT typname,format_type(typbasetype,typtypmod) FROM pg_type
                WHERE typnamespace=$1 AND typtype='d' AND has_type_privilege(oid,'USAGE') ORDER BY typname".into(),
        Sequences=>"SELECT c.relname,format_type(s.seqtypid,NULL)||' · step '||s.seqincrement::text
                FROM pg_class c JOIN pg_sequence s ON s.seqrelid=c.oid WHERE c.relnamespace=$1
                AND CASE WHEN c.relkind='S' THEN has_sequence_privilege(s.seqrelid,'SELECT,USAGE,UPDATE')
                         ELSE false END ORDER BY c.relname".into(),
        Operators=>"SELECT oprname||' ('||oprleft::regtype::text||', '||oprright::regtype::text||')',
                oprresult::regtype::text FROM pg_operator WHERE oprnamespace=$1 ORDER BY oprname,oid".into(),
        Collations=>"SELECT collname,COALESCE(collcollate,collprovider::text) FROM pg_collation
                WHERE collnamespace=$1 ORDER BY collname,oid".into(),
        Extensions=>"SELECT extname,extversion FROM pg_extension ORDER BY extname".into(),
        AccessMethods=>"SELECT amname,CASE amtype WHEN 'i' THEN 'INDEX' ELSE 'TABLE' END FROM pg_am ORDER BY amname".into(),
        Languages=>"SELECT lanname,CASE WHEN lanpltrusted THEN 'TRUSTED' ELSE '' END FROM pg_language ORDER BY lanname".into(),
        Roles=>"SELECT rolname, CASE WHEN rolcanlogin THEN 'Login' ELSE 'Group' END FROM pg_roles ORDER BY rolname".into(),
        Tablespaces=>"SELECT spcname,pg_get_userbyid(spcowner) FROM pg_tablespace ORDER BY spcname".into(),
        Casts=>"SELECT format_type(castsource,NULL)||' → '||format_type(casttarget,NULL),
            CASE castcontext WHEN 'i' THEN 'Implicit' WHEN 'a' THEN 'Assignment' ELSE 'Explicit' END
            FROM pg_cast ORDER BY 1,oid".into(),
        _=>bail!(tr::pg_category())
    })
}

fn sqlite_items(
    source: &Source,
    kind: Category,
    offset: i64,
    cancel: &Cancel,
) -> Result<Vec<(String, String)>> {
    let sql=match kind {
        Functions|Aggregates|WindowFunctions=>{
            let code=match kind{Functions=>"s",Aggregates=>"a",_=>"w"};
            format!("SELECT name||'('||CASE WHEN narg=-1 THEN '…' ELSE narg END||')',
                enc||CASE builtin WHEN 1 THEN ' · built-in' ELSE ' · extension' END
                FROM pragma_function_list WHERE type='{code}' ORDER BY name,narg,enc")
        }
        Modules=>"SELECT name,'Virtual table' FROM pragma_module_list ORDER BY name".into(),
        Collations=>"SELECT name,'String comparison' FROM pragma_collation_list ORDER BY name".into(),
        Storage=>"SELECT column1,column2 FROM (VALUES ('NULL','No value'),('INTEGER','Integer'),('REAL','Real'),('TEXT','Text'),('BLOB','Bytes'))".into(),
        _=>bail!(tr::sqlite_category())
    };
    let db = source.sqlite()?;
    let _guard = cancel.sqlite(&db)?;
    let mut statement = db.prepare(&format!("{sql} LIMIT ?1 OFFSET ?2"))?;
    Ok(statement
        .query_map([PAGE_SIZE as i64 + 1, offset], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

// Preserve the PostgreSQL OID separately. A routine signature is for display,
// and may contain quoted identifiers, parentheses and commas.
#[derive(Clone, Debug)]
pub struct Object {
    pub schema: String,
    pub kind: Category,
    pub name: String,
    pub detail: String,
    pub(super) routine_id: Option<u32>,
}

impl Entries {
    pub fn routine_bytes(&self) -> usize {
        self.routine_ids.capacity() * size_of::<u32>()
    }

    pub fn object(&self, index: usize, schema: &str, kind: Category) -> Option<Object> {
        let (name, detail) = self.items.get(index)?;
        Some(Object {
            schema: schema.to_owned(),
            kind,
            name: name.clone(),
            detail: kind.detail(detail),
            routine_id: self.routine_ids.get(index).copied(),
        })
    }
}

impl Object {
    pub fn definition(&self, source: &Source) -> Result<String> {
        match source {
            Source::Server(p) if p.engine == server::Engine::Ms => {
                p.ms_object_script(&self.schema, &self.name, self.kind)
            }
            Source::Server(_) if matches!(self.kind, Functions | Procedures) => {
                source.routine_definition(&self.schema, &self.name)
            }
            Source::Driver(p) => p.connect()?.object_definition(self),
            Source::Postgres(_)
                if matches!(self.kind, Functions | Procedures | WindowFunctions)
                    || (self.kind == Types && self.detail == "enum") =>
            {
                let mut client = pg::connect(source)?;
                let mut tx = client.build_transaction().read_only(true).start()?;
                tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
                let body = if let Some(id) = self.routine_id {
                    let row = tx.query_one(
                        "SELECT pg_get_functiondef(p.oid)
                        FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace
                        WHERE p.oid=$1 AND n.nspname=$2 AND p.prokind<>'a'
                          AND has_function_privilege(p.oid,'EXECUTE')
                          AND p.proname||'('||pg_get_function_identity_arguments(p.oid)||')'=$3",
                        &[&id, &self.schema, &self.name],
                    )?;
                    row.try_get::<_, String>(0)?
                } else {
                    let values=tx.query("SELECT quote_literal(e.enumlabel::text) FROM pg_enum e
                         JOIN pg_type t ON t.oid=e.enumtypid JOIN pg_namespace n ON n.oid=t.typnamespace
                         WHERE n.nspname=$1 AND t.typname=$2 AND has_type_privilege(t.oid,'USAGE')
                         ORDER BY e.enumsortorder", &[&self.schema,&self.name])?;
                    values
                        .into_iter()
                        .map(|r| r.try_get::<_, String>(0))
                        .collect::<std::result::Result<Vec<_>, _>>()?
                        .join("\n")
                };
                tx.rollback()?;
                Ok(body)
            }
            _ => Ok(String::new()),
        }
    }
}
