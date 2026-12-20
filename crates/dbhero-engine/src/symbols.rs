//! Completion metadata only. Editor text is never sent to the server.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Function,
    Aggregate,
    Window,
    Procedure,
    Type,
    Collation,
    Module,
}

pub struct Symbol {
    pub schema: String,
    pub name: String,
    pub kind: Kind,
    pub signature: String,
    pub result: String,
    pub visible: bool,
    pub description: String,
}
#[derive(Default)]
pub struct Symbols {
    pub items: Vec<Symbol>,
    pub path: Vec<String>,
}

pub type Relation = (String, String);
pub type Columns = Vec<(String, String)>;

// SQLite exposes arity through pragma_function_list, but omits parameter names.
fn sqlite_signature(name: &str, count: i32) -> String {
    let args = match (name, count) {
        ("substr" | "substring", 2) => "text, start",
        ("substr" | "substring", 3) => "text, start, length",
        ("replace", 3) => "text, pattern, replacement",
        ("trim" | "ltrim" | "rtrim", 2) => "text, characters",
        ("trim" | "ltrim" | "rtrim" | "lower" | "upper" | "length", 1) => "text",
        ("round" | "abs", 1) => "number",
        ("round", 2) => "number, digits",
        ("group_concat", 1) => "value",
        ("group_concat" | "string_agg", 2) => "value, separator",
        ("count" | "min" | "max" | "sum" | "avg" | "total", 1) => "expression",
        ("coalesce" | "min" | "max", -1) => "value, …",
        ("nullif", 2) => "value, other",
        ("ifnull", 2) => "value, replacement",
        ("typeof" | "hex" | "quote", 1) => "value",
        ("instr", 2) => "text, needle",
        ("strftime", -1) => "format, time, …",
        ("json_extract", -1) => "document, path, …",
        ("json_object", -1) => "key, value, …",
        ("printf" | "format", -1) => "format, …",
        (_, -1) => "…",
        _ => {
            return (1..=count)
                .map(|i| format!("arg{i}"))
                .collect::<Vec<_>>()
                .join(", ");
        }
    };
    args.to_owned()
}

impl Source {
    #[cfg(any(test, feature = "test-support"))]
    pub fn symbols(&self) -> Result<Symbols> {
        self.symbols_in(None)
    }
    pub fn symbols_in(&self, schema: Option<&str>) -> Result<Symbols> {
        crate::logging::operation(
            self,
            "editor_symbols",
            || {
                if let Self::Server(p) = self {
                    return p.symbols();
                }
                if let Self::Driver(p) = self {
                    return p.connect()?.symbols();
                }
                #[cfg(feature = "duckdb")]
                {
                    if let Self::DuckDb(p) = self {
                        return duck::symbols(p);
                    }
                }
                let mut out = Symbols::default();
                if !self.pg() {
                    let db = self.sqlite()?;
                    out.path.push("main".into());
                    let mut stmt = db.prepare(
                        "SELECT DISTINCT name,type,narg FROM pragma_function_list
                    UNION ALL SELECT name,'c',0 FROM pragma_collation_list
                    UNION ALL SELECT name,'m',0 FROM pragma_module_list ORDER BY 1,3",
                    )?;
                    let mut rows = stmt.query([])?;
                    while let Some(row) = rows.next()? {
                        let count: i32 = row.get(2)?;
                        let kind = match row.get::<_, String>(1)?.as_str() {
                            "w" => Kind::Window,
                            "a" => Kind::Aggregate,
                            "c" => Kind::Collation,
                            "m" => Kind::Module,
                            _ => Kind::Function,
                        };
                        let name: String = row.get(0)?;
                        out.items.push(Symbol {
                            signature: sqlite_signature(&name, count),
                            name,
                            schema: String::new(),
                            kind,
                            result: String::new(),
                            visible: true,
                            description: String::new(),
                        });
                    }
                    return Ok(out);
                }
                let mut client = pg::connect(self)?;
                let mut tx = client.build_transaction().read_only(true).start()?;
                out.path = pg::namespace(&mut tx, schema)?.path;
                // Visibility is signature-specific. Ask before changing the session's search path.
                for row in tx.query(
                    "SELECT n.nspname, p.proname, p.prokind::text,
                            pg_catalog.pg_get_function_identity_arguments(p.oid),
                            coalesce(pg_catalog.pg_get_function_result(p.oid),''),
                            pg_catalog.pg_function_is_visible(p.oid),
                            pg_catalog.left(pg_catalog.obj_description(p.oid,'pg_proc'), 512)
                     FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
                     WHERE pg_catalog.has_schema_privilege(n.oid,'USAGE')
                       AND pg_catalog.has_function_privilege(p.oid,'EXECUTE')
                     ORDER BY (n.nspname='pg_catalog') DESC, n.nspname, p.proname, p.oid LIMIT 16384",
                    &[],
                )? {
                    out.items.push(Symbol {
                        schema: row.try_get(0)?,
                        name: row.try_get(1)?,
                        kind: match row.try_get::<_, &str>(2)? {
                            "p" => Kind::Procedure,
                            "a" => Kind::Aggregate,
                            "w" => Kind::Window,
                            _ => Kind::Function,
                        },
                        signature: row.try_get(3)?,
                        result: row.try_get(4)?,
                        visible: row.try_get(5)?,
                        description:row.try_get::<_,Option<String>>(6)?.unwrap_or_default(),
                    });
                }
                tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
                for row in tx.query(
                "SELECT n.nspname,t.typname,CASE t.typtype WHEN 'd' THEN 'domain' WHEN 'e' THEN 'enum'
                     WHEN 'c' THEN 'composite' ELSE 'type' END
                 FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace
                 LEFT JOIN pg_class c ON c.oid=t.typrelid
                 WHERE (t.typrelid=0 OR c.relkind='c') AND t.typcategory<>'A' AND t.typtype<>'p'
                   AND has_schema_privilege(n.oid,'USAGE') AND has_type_privilege(t.oid,'USAGE')
                 UNION ALL SELECT n.nspname, c.collname, 'collation' FROM pg_collation c
                 JOIN pg_namespace n ON n.oid=c.collnamespace WHERE has_schema_privilege(n.oid,'USAGE')
                 LIMIT 8192",&[])?{
                let schema:String=row.try_get(0)?;
                let result:String=row.try_get(2)?;
                out.items.push(Symbol{description:String::new(),visible:out.path.contains(&schema),schema,name:row.try_get(1)?,
                    kind:if result=="collation"{Kind::Collation}else{Kind::Type},
                    result,signature:String::new()});
            }
                tx.rollback()?;
                Ok(out)
            },
            |s| s.items.len(),
        )
    }

    pub fn editor_columns(&self, tables: &[Relation]) -> Result<Vec<Columns>> {
        crate::logging::operation(
            self,
            "editor_columns",
            || {
                if let Self::Server(p) = self {
                    return p.editor_columns(tables);
                }
                if let Self::Driver(p) = self {
                    return p.connect()?.columns(tables);
                }
                #[cfg(feature = "duckdb")]
                {
                    if let Self::DuckDb(p) = self {
                        return duck::editor_columns(p, tables);
                    }
                }
                if !self.pg() {
                    let db = self.sqlite()?;
                    let mut stmt = db.prepare(
                        "SELECT name,type FROM pragma_table_xinfo(?1) WHERE hidden<>1 ORDER BY cid",
                    )?;
                    return tables
                        .iter()
                        .map(|(_, name)| {
                            Ok(stmt
                                .query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))?
                                .collect::<rusqlite::Result<_>>()?)
                        })
                        .collect();
                }
                let mut client = pg::connect(self)?;
                let mut tx = client.build_transaction().read_only(true).start()?;
                tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
                let (schemas, names): (Vec<_>, Vec<_>) = tables.iter().cloned().unzip();
                let mut out = vec![vec![]; tables.len()];
                for r in tx.query(
                    "SELECT ref.idx, a.attname, format_type(a.atttypid,a.atttypmod)
                FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS ref(ns, name, idx)
                JOIN pg_namespace n ON n.nspname=ref.ns
                JOIN pg_class c ON c.relnamespace=n.oid AND c.relname=ref.name
                JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
                WHERE has_table_privilege(c.oid,'SELECT') ORDER BY ref.idx,a.attnum",
                    &[&schemas, &names],
                )? {
                    let i: i64 = r.try_get(0)?;
                    out[i as usize - 1].push((r.try_get(1)?, r.try_get(2)?));
                }
                tx.rollback()?;
                Ok(out)
            },
            |out| out.iter().map(Vec::len).sum(),
        )
    }
}

impl Source {
    pub fn routine_definition(&self, schema: &str, name: &str) -> Result<String> {
        match self {
            Self::Postgres(_) => {
                let mut client = pg::connect(self)?;
                let mut tx = client.build_transaction().read_only(true).start()?;
                tx.batch_execute("SET LOCAL search_path TO pg_catalog")?;
                let rows = tx.query(
                    "SELECT pg_get_functiondef(p.oid) FROM pg_proc p
                    JOIN pg_namespace n ON n.oid=p.pronamespace
                    WHERE n.nspname=$1 AND p.proname=$2 AND p.prokind<>'a'
                    AND has_function_privilege(p.oid,'EXECUTE') ORDER BY p.oid LIMIT 24",
                    &[&schema, &name],
                )?;
                let defs = rows
                    .into_iter()
                    .map(|r| r.try_get::<_, String>(0))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                tx.rollback()?;
                Ok(defs.join("\n\n"))
            }
            Self::Server(p) => p.routine_definition(schema, name),
            Self::Driver(p) => p.connect()?.routine_definition(schema, name),
            _ => Ok(String::new()),
        }
    }
}
