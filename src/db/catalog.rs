use super::*;
use crate::i18n as tr;

pub const PAGE_SIZE: usize = 64;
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
    Modules,
    Storage,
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
    Extensions,
];
pub const SQLITE: &[Category] = &[
    Functions,
    Aggregates,
    WindowFunctions,
    Storage,
    Collations,
    Modules,
];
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
            Modules => tr::modules(),
            Storage => tr::storage_classes(),
        }
    }
}

pub struct Entries {
    pub items: Vec<(String, String)>,
    pub more: bool,
    pub page: usize,
}

impl Category {
    // Translate only metadata produced by our catalog queries, never object names.
    pub fn detail(self, value: &str) -> String {
        match (self, value) {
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
    pub fn objects(&self, schema: &str, kind: Category, page: usize) -> Result<Entries> {
        crate::logging::operation(
            self,
            "objects",
            || {
                let offset = page.checked_mul(PAGE_SIZE).context(tr::invalid_page())? as i64;
                let mut items = if self.pg() {
                    postgres_items(self, schema, kind, offset)?
                } else {
                    sqlite_items(self, kind, offset)?
                };
                let more = items.len() > PAGE_SIZE;
                items.truncate(PAGE_SIZE);
                Ok(Entries { items, more, page })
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
) -> Result<Vec<(String, String)>> {
    let query=match kind {
        Functions|Procedures|Aggregates|WindowFunctions=>{
            let code=match kind{Functions=>"f",Procedures=>"p",Aggregates=>"a",_=>"w"};
            format!("SELECT p.proname||'('||pg_get_function_identity_arguments(p.oid)||')',
                COALESCE(pg_get_function_result(p.oid),'PROCEDURE')||' · '||l.lanname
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
        Extensions=>"SELECT extname,extversion FROM pg_extension WHERE extnamespace=$1 ORDER BY extname".into(),
        _=>bail!(tr::pg_category())
    };
    let mut client = pg::connect(source)?;
    let mut tx = client.build_transaction().read_only(true).start()?;
    tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
    let ns: u32 = tx
        .query_one(
            "SELECT oid FROM pg_namespace WHERE nspname=$1 AND has_schema_privilege(oid,'USAGE')",
            &[&schema],
        )?
        .try_get(0)?;
    let rows = tx.query(
        &format!("{query} LIMIT $2 OFFSET $3"),
        &[&ns, &((PAGE_SIZE + 1) as i64), &offset],
    )?;
    tx.rollback()?;
    rows.into_iter()
        .map(|r| Ok((r.try_get(0)?, r.try_get(1)?)))
        .collect()
}

fn sqlite_items(source: &Source, kind: Category, offset: i64) -> Result<Vec<(String, String)>> {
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
    let mut statement = db.prepare(&format!("{sql} LIMIT ?1 OFFSET ?2"))?;
    Ok(statement
        .query_map([PAGE_SIZE as i64 + 1, offset], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}
