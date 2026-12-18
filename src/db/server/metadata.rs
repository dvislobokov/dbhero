use super::*;
use crate::db::{
    catalog::{Category, PAGE_SIZE},
    symbols::{Columns, Kind as SymbolKind, Relation, Symbol, Symbols},
};
use std::collections::BTreeMap;

const MS_CATALOG:&str = "SELECT s.name, o.name, o.type
 FROM sys.schemas s LEFT JOIN sys.objects o ON s.schema_id=o.schema_id AND o.type IN ('U','V')
 AND o.is_ms_shipped=0 AND HAS_PERMS_BY_NAME(QUOTENAME(s.name)+'.'+QUOTENAME(o.name),'OBJECT','SELECT')=1
 WHERE s.name NOT IN ('sys','INFORMATION_SCHEMA','guest','db_owner','db_accessadmin','db_securityadmin',
   'db_ddladmin','db_backupoperator','db_datareader','db_datawriter','db_denydatareader','db_denydatawriter')
 ORDER BY s.name, o.type, o.name";
const MY_CATALOG:&str = "SELECT TABLE_SCHEMA,TABLE_NAME,TABLE_TYPE
 FROM information_schema.TABLES WHERE TABLE_SCHEMA=DATABASE() AND TABLE_TYPE IN ('BASE TABLE','VIEW','SYSTEM VERSIONED')
 ORDER BY TABLE_TYPE,TABLE_NAME";

const MS_COLUMN_TYPES:&str = "SELECT c.name,CASE WHEN t.is_user_defined=1 THEN QUOTENAME(SCHEMA_NAME(t.schema_id))+'.'+QUOTENAME(t.name)
 ELSE CONCAT(t.name, CASE WHEN t.name IN ('varchar','char','varbinary','binary','nvarchar','nchar')
 THEN CONCAT('(',CASE WHEN c.max_length=-1 THEN 'max' ELSE CONVERT(varchar(8),c.max_length/CASE WHEN t.name LIKE 'n%' THEN 2 ELSE 1 END) END,')')
 WHEN t.name IN ('decimal','numeric') THEN CONCAT('(',c.precision,',',c.scale,')')
 WHEN t.name IN ('time','datetime2','datetimeoffset') THEN CONCAT('(',c.scale,')')
 WHEN t.name='float' THEN CONCAT('(',c.precision,')') ELSE '' END) END";
const MS_COLUMN_DETAILS:&str = ",
 CASE WHEN c.is_nullable=1 THEN '' ELSE ' NOT NULL' END,COALESCE(OBJECT_DEFINITION(c.default_object_id),''),
 CONVERT(nvarchar(4000),ep.value),
 CASE WHEN c.is_identity=1 OR c.is_computed=1 OR c.generated_always_type<>0 OR c.system_type_id=189 THEN 'Y' ELSE 'N' END,
 CASE WHEN c.default_object_id<>0 OR c.is_identity=1 THEN 'Y' ELSE 'N' END,
 c.collation_name,OBJECT_NAME(c.default_object_id),CONVERT(int,c.is_computed),cc.definition,CONVERT(int,cc.is_persisted),
 CONVERT(int,c.is_identity),CONVERT(nvarchar(128),ic.seed_value),CONVERT(nvarchar(128),ic.increment_value),
 CONVERT(int,ic.is_not_for_replication),CONVERT(int,c.is_rowguidcol),CONVERT(int,c.is_sparse),
 CASE WHEN c.generated_always_type<>0 OR c.is_filestream=1 OR c.encryption_type IS NOT NULL OR c.is_masked=1
 OR c.xml_collection_id<>0 OR c.is_column_set=1 OR c.is_hidden=1 THEN 'Y' ELSE 'N' END
 FROM sys.columns c JOIN sys.objects o ON o.object_id=c.object_id
 JOIN sys.types t ON c.user_type_id=t.user_type_id
 LEFT JOIN sys.computed_columns cc ON cc.object_id=c.object_id AND cc.column_id=c.column_id
 LEFT JOIN sys.identity_columns ic ON ic.object_id=c.object_id AND ic.column_id=c.column_id
 LEFT JOIN sys.extended_properties ep ON ep.major_id=c.object_id AND ep.minor_id=c.column_id
 AND ep.class=1 AND ep.name='MS_Description'
 WHERE SCHEMA_NAME(o.schema_id)=@P1 AND o.name=@P2 ORDER BY c.column_id";
const MY_COLUMNS: &str = "SELECT COLUMN_NAME,COLUMN_TYPE,IF(IS_NULLABLE='YES','',' NOT NULL'),
 COLUMN_DEFAULT,COLUMN_COMMENT,
 IF(COALESCE(GENERATION_EXPRESSION,'')<>'','Y','N'),IF(COLUMN_DEFAULT IS NOT NULL OR EXTRA LIKE '%auto_increment%','Y','N')
 FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=? AND TABLE_NAME=?
 ORDER BY ORDINAL_POSITION";

const MS_INDEXES:&str = "SELECT i.name,CASE WHEN i.is_primary_key=1 THEN 'PK' WHEN i.is_unique=1 THEN 'UNIQUE' ELSE '' END,
 c.name,CASE WHEN ic.is_included_column=1 THEN 'INCLUDE' WHEN ic.is_descending_key=1 THEN 'DESC' ELSE '' END,
 i.type_desc,CONVERT(int,i.is_unique_constraint),i.filter_definition,CONVERT(int,i.has_filter),CONVERT(int,i.is_disabled)
 FROM sys.indexes i JOIN sys.objects o ON o.object_id=i.object_id
 JOIN sys.index_columns ic ON ic.object_id=i.object_id AND ic.index_id=i.index_id
 JOIN sys.columns c ON c.object_id=ic.object_id AND c.column_id=ic.column_id
 WHERE SCHEMA_NAME(o.schema_id)=@P1 AND o.name=@P2 AND i.index_id>0 AND i.is_hypothetical=0
 ORDER BY i.name,ic.is_included_column,ic.key_ordinal,ic.index_column_id";
const MY_INDEXES:&str = "SELECT INDEX_NAME,IF(INDEX_NAME='PRIMARY','PK',IF(NON_UNIQUE=0,'UNIQUE','')),
 COALESCE(COLUMN_NAME,'…'),IF(COLLATION='D','DESC','')
 FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY INDEX_NAME,SEQ_IN_INDEX";

const MS_FK:&str = "SELECT k.name,SCHEMA_NAME(src.schema_id),src.name,sc.name,SCHEMA_NAME(dst.schema_id),dst.name,dc.name,
 k.delete_referential_action_desc,k.update_referential_action_desc,CONVERT(int,k.is_not_for_replication),
 CONVERT(int,k.is_not_trusted),CONVERT(int,k.is_disabled)
 FROM sys.foreign_keys k JOIN sys.foreign_key_columns f ON k.object_id=f.constraint_object_id
 JOIN sys.objects src ON src.object_id=f.parent_object_id JOIN sys.objects dst ON dst.object_id=f.referenced_object_id
 JOIN sys.columns sc ON sc.object_id=src.object_id AND sc.column_id=f.parent_column_id
 JOIN sys.columns dc ON dc.object_id=dst.object_id AND dc.column_id=f.referenced_column_id
 WHERE (SCHEMA_NAME(src.schema_id)=@P1 AND src.name=@P2) OR (SCHEMA_NAME(dst.schema_id)=@P1 AND dst.name=@P2)
 ORDER BY k.object_id,f.constraint_column_id";
const MY_FK:&str = "SELECT CONSTRAINT_NAME,TABLE_SCHEMA,TABLE_NAME,COLUMN_NAME,
 REFERENCED_TABLE_SCHEMA,REFERENCED_TABLE_NAME,REFERENCED_COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE
 WHERE REFERENCED_TABLE_NAME IS NOT NULL AND ((TABLE_SCHEMA=? AND TABLE_NAME=?) OR (REFERENCED_TABLE_SCHEMA=? AND REFERENCED_TABLE_NAME=?))
 ORDER BY TABLE_SCHEMA,TABLE_NAME,CONSTRAINT_NAME,ORDINAL_POSITION";

struct Metadata<'a> {
    profile: &'a Arc<Profile>,
    session: Session,
    cancel: &'a Cancel,
}

impl Metadata<'_> {
    fn meta(&mut self, sql: &str, values: &[&str]) -> Result<Vec<Vec<String>>> {
        self.cancel.check()?;
        match &mut self.session {
            Session::Ms(client) => client.metadata_cancel(sql, values, self.cancel),
            Session::My(client) => {
                let _guard = maria::register(self.profile, client, self.cancel)?;
                maria::metadata(client, sql, values)
            }
        }
    }
}

impl Profile {
    pub(in crate::db) fn search_rows(
        self: &Arc<Self>,
        sql: &str,
        pattern: &str,
        cancel: &Cancel,
    ) -> Result<Vec<Vec<String>>> {
        let mut connection = self.metadata(cancel)?;
        if self.ms() {
            connection.meta(sql, &[pattern])
        } else {
            connection.meta(sql, &[pattern, pattern, pattern])
        }
    }

    fn metadata<'a>(self: &'a Arc<Self>, cancel: &'a Cancel) -> Result<Metadata<'a>> {
        cancel.check()?;
        let session = self.connect()?;
        cancel.check()?;
        Ok(Metadata {
            profile: self,
            session,
            cancel,
        })
    }
    fn ms(&self) -> bool {
        self.engine == Engine::Ms
    }
    fn column_sql(&self) -> String {
        if self.ms() {
            format!("{MS_COLUMN_TYPES}{MS_COLUMN_DETAILS}")
        } else {
            MY_COLUMNS.to_owned()
        }
    }
    pub fn catalog(self: &Arc<Self>, cancel: &Cancel) -> Result<Catalog> {
        let mut conn = self.metadata(cancel)?;
        let namespace = conn.session.namespace()?;
        let mut catalog = Catalog {
            namespace,
            ..Default::default()
        };
        let databases = if self.ms() {
            "SELECT name FROM sys.databases WHERE state=0 AND name<>DB_NAME()
             AND HAS_DBACCESS(name)=1 ORDER BY name"
        } else {
            "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA
             WHERE SCHEMA_NAME<>DATABASE() ORDER BY SCHEMA_NAME"
        };
        // Some managed instances limit access to the server catalog.
        // Reading the selected database must still work in that case.
        if let Ok(rows) = conn.meta(databases, &[]) {
            catalog.siblings = rows
                .into_iter()
                .filter_map(|row| row.into_iter().next())
                .collect();
        }
        if !self.ms() {
            catalog.schemas.push(catalog.namespace.database.clone());
        }
        let rows = conn
            .meta(if self.ms() { MS_CATALOG } else { MY_CATALOG }, &[])
            .map_err(|error| {
                let connected = match &conn.session {
                    Session::Ms(client) => client.usable_after(&error),
                    Session::My(_) => matches!(
                        error.downcast_ref::<mysql::Error>(),
                        Some(mysql::Error::MySqlError(_))
                    ),
                };
                if connected {
                    error.context(CatalogUnavailable(catalog.namespace.clone()))
                } else {
                    error
                }
            })?;
        for row in rows {
            let schema = &row[0];
            if catalog.schemas.last() != Some(schema) {
                catalog.schemas.push(schema.clone());
            }
            if row[1].is_empty() {
                continue;
            }
            let view = matches!(row[2].trim(), "V" | "VIEW");
            catalog.tables.push(Table {
                schema: schema.clone(),
                name: row[1].clone(),
                view,
                relation: if view { "Views" } else { "Tables" },
                ..Default::default()
            });
        }
        Ok(catalog)
    }
    pub fn editor_columns(&self, tables: &[Relation]) -> Result<Vec<Columns>> {
        let mut conn = self.connect()?;
        // Completion needs names and types only. Keep the joins for generated
        // expressions, identity metadata and extended properties out of this path.
        let query = if self.ms() {
            format!(
                "{MS_COLUMN_TYPES}
              FROM sys.columns c JOIN sys.objects o ON o.object_id=c.object_id
              JOIN sys.types t ON c.user_type_id=t.user_type_id
              WHERE SCHEMA_NAME(o.schema_id)=@P1 AND o.name=@P2 ORDER BY c.column_id"
            )
        } else {
            "SELECT COLUMN_NAME,COLUMN_TYPE FROM information_schema.COLUMNS
             WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY ORDINAL_POSITION"
                .into()
        };
        tables
            .iter()
            .map(|(schema, name)| {
                Ok(conn
                    .meta(&query, &[schema, name])?
                    .into_iter()
                    .map(|mut row| (std::mem::take(&mut row[0]), std::mem::take(&mut row[1])))
                    .collect())
            })
            .collect()
    }
    pub fn describe(self: &Arc<Self>, schema: &str, name: &str, cancel: &Cancel) -> Result<Table> {
        let mut conn = self.metadata(cancel)?;
        let ms = self.ms();
        let args = [schema, name];
        let meta=conn.meta(if ms{
            "SELECT o.type, OBJECT_DEFINITION(o.object_id), CONVERT(nvarchar(4000),ep.value),'' FROM sys.objects o
             LEFT JOIN sys.extended_properties ep ON ep.major_id=o.object_id AND ep.minor_id=0 AND ep.class=1 AND ep.name='MS_Description'
             WHERE SCHEMA_NAME(o.schema_id)=@P1 AND o.name=@P2 AND o.type IN ('U','V')"
        }else{
            "SELECT TABLE_TYPE,'',TABLE_COMMENT,ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?"
        },&args)?.into_iter().next().context(tr::table_unavailable())?;
        let view = matches!(meta[0].trim(), "VIEW" | "V");
        let mut t = Table {
            schema: schema.into(),
            name: name.into(),
            loaded: true,
            view,
            transactional: !view && (ms || meta[3].eq_ignore_ascii_case("InnoDB")),
            relation: if view { "Views" } else { "Tables" },
            ddl: meta[1].clone(),
            comment: meta[2].clone(),
            ..Default::default()
        };
        if !ms {
            let quote = |s| self.engine.dialect().ident(s, true);
            if let Ok(rows) = conn.meta(
                &format!("SHOW CREATE TABLE {}.{}", quote(schema), quote(name)),
                &[],
            ) && let Some(ddl) = rows.first().and_then(|r| r.get(1))
            {
                t.ddl = ddl.clone();
            }
        }
        let mut indexes = BTreeMap::<String, (String, Vec<String>)>::new();
        let index_rows = conn.meta(if ms { MS_INDEXES } else { MY_INDEXES }, &args)?;
        for row in &index_rows {
            if row[1] == "PK" && row[3] != "INCLUDE" {
                t.primary.push(row[2].clone());
            }
            let (_, cols) = indexes
                .entry(row[0].clone())
                .or_insert_with(|| (row[1].clone(), vec![]));
            cols.push(format!("{} {}", row[2], row[3]).trim_end().to_owned());
        }
        let columns = conn.meta(&self.column_sql(), &args)?;
        for row in &columns {
            let mut ty = format!("{}{}", row[1], row[2]);
            if !row[3].is_empty() {
                ty.push_str(&format!(" DEFAULT {}", row[3]));
            }
            if !row[4].is_empty() {
                ty.push_str(&format!(" · {}", row[4]));
            }
            if t.primary.contains(&row[0]) {
                ty.push_str(" · PK");
            }
            t.fields.push(edit::Field {
                name: row[0].clone(),
                ty: row[1].clone(),
                editor: if ms {
                    edit::Editor::declared(&row[1])
                } else {
                    edit::Editor::mysql(&row[1])
                },
                nullable: row[2].is_empty(),
                generated: row[5] == "Y",
                defaulted: row[6] == "Y",
            });
            t.add(COL, row[0].clone(), ty);
        }
        for (index, (kind, cols)) in indexes {
            let detail = format!("{} ({})", kind, cols.join(", "))
                .trim_start()
                .to_owned();
            if !kind.is_empty() {
                t.add(KEY, index.clone(), detail.clone());
            }
            t.add(IDX, index, detail);
        }
        let fk = if ms {
            conn.meta(MS_FK, &args)?
        } else {
            conn.meta(MY_FK, &[schema, name, schema, name])?
        };
        for r in &fk {
            if r[1] == schema && r[2] == name {
                t.link(&r[0], false, &r[4], &r[5], &r[3], &r[6]);
            }
            if r[4] == schema && r[5] == name {
                t.link(&r[0], true, &r[1], &r[2], &r[6], &r[3]);
            }
        }
        t.link_groups();
        let trigger = if ms {
            "SELECT tr.name, OBJECT_DEFINITION(tr.object_id) FROM sys.triggers tr JOIN sys.objects o ON o.object_id=tr.parent_id WHERE SCHEMA_NAME(o.schema_id)=@P1 AND o.name=@P2 ORDER BY tr.name"
        } else {
            "SELECT TRIGGER_NAME, ACTION_STATEMENT FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA=? AND EVENT_OBJECT_TABLE=? ORDER BY TRIGGER_NAME"
        };
        for r in conn.meta(trigger, &args)? {
            t.add(TRIGGER, r[0].clone(), r[1].clone());
        }
        if ms {
            let checks = conn.meta(
                "SELECT k.name,k.definition,CONVERT(int,k.is_not_for_replication),
                CONVERT(int,k.is_not_trusted),CONVERT(int,k.is_disabled)
                FROM sys.check_constraints k JOIN sys.objects o ON o.object_id=k.parent_object_id
                WHERE SCHEMA_NAME(o.schema_id)=@P1 AND o.name=@P2 ORDER BY k.name",
                &args,
            )?;
            for r in &checks {
                t.add(CHECK, r[0].clone(), r[1].clone());
                if r[4] == "0" {
                    edit::Editor::mark_checked_json(&mut t.fields, &r[1], true);
                }
            }
            if !view {
                t.ddl =
                    ms_script::table(&t, &columns, &index_rows, &fk, &checks).unwrap_or_default();
            }
        } else if self.engine == Engine::Maria
            && t.fields
                .iter()
                .any(|f| f.ty.eq_ignore_ascii_case("longtext"))
        {
            // MariaDB exposes JSON as LONGTEXT with a JSON_VALID constraint.
            // Older versions may not expose CHECK_CONSTRAINTS at all.
            if let Ok(rows) = conn.meta(
                "SELECT CHECK_CLAUSE FROM information_schema.CHECK_CONSTRAINTS
                 WHERE CONSTRAINT_SCHEMA=? AND TABLE_NAME=?",
                &args,
            ) {
                for row in rows {
                    edit::Editor::mark_checked_json(&mut t.fields, &row[0], false);
                }
            }
        }
        Ok(t)
    }

    pub fn objects(
        self: &Arc<Self>,
        schema: &str,
        kind: Category,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>> {
        use Category::*;
        let sql = match (self.ms(), kind) {
            (true, Functions) => {
                "SELECT o.name,o.type_desc FROM sys.objects o WHERE o.type IN ('FN','TF','IF','FS','FT') AND SCHEMA_NAME(o.schema_id)=@P1"
            }
            (true, Procedures) => {
                "SELECT o.name,o.type_desc FROM sys.objects o WHERE o.type IN ('P','PC') AND SCHEMA_NAME(o.schema_id)=@P1"
            }
            (true, Types) => {
                "SELECT name,TYPE_NAME(system_type_id) FROM sys.types WHERE is_user_defined=1 AND SCHEMA_NAME(schema_id)=@P1"
            }
            (true, Sequences) => {
                "SELECT name,CONVERT(nvarchar(128),increment) FROM sys.sequences WHERE SCHEMA_NAME(schema_id)=@P1"
            }
            (true, Synonyms) => {
                "SELECT name,base_object_name FROM sys.synonyms WHERE SCHEMA_NAME(schema_id)=@P1"
            }
            (false, Functions) => {
                "SELECT ROUTINE_NAME,DTD_IDENTIFIER FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=? AND ROUTINE_TYPE='FUNCTION'"
            }
            (false, Procedures) => {
                "SELECT ROUTINE_NAME,SECURITY_TYPE FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=? AND ROUTINE_TYPE='PROCEDURE'"
            }
            (false, Events) => {
                "SELECT EVENT_NAME,STATUS FROM information_schema.EVENTS WHERE EVENT_SCHEMA=?"
            }
            (false, Sequences) => {
                "SELECT TABLE_NAME,ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_TYPE='SEQUENCE'"
            }
            _ => bail!(tr::driver_unavailable()),
        };
        let limit = PAGE_SIZE + 1;
        let sql = if self.ms() {
            format!("{sql} ORDER BY 1 OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY")
        } else {
            format!("{sql} ORDER BY 1 LIMIT {limit} OFFSET {offset}")
        };
        Ok(self
            .metadata(cancel)?
            .meta(&sql, &[schema])?
            .into_iter()
            .map(|r| (r[0].clone(), r[1].clone()))
            .collect())
    }

    pub fn symbols(&self) -> Result<Symbols> {
        let mut conn = self.connect()?;
        let ns = conn.namespace()?;
        let sql = if self.ms() {
            "SELECT TOP (16384) SCHEMA_NAME(o.schema_id),o.name,CASE WHEN o.type IN ('P','PC') THEN 'PROCEDURE' ELSE 'FUNCTION' END,
             COALESCE(TYPE_NAME(ret.user_type_id),o.type_desc),
             (SELECT STRING_AGG(CONVERT(nvarchar(max),p.name+' '+TYPE_NAME(p.user_type_id)),', ') WITHIN GROUP (ORDER BY p.parameter_id)
                 FROM sys.parameters p WHERE p.object_id=o.object_id AND p.parameter_id>0),
             (SELECT CONVERT(nvarchar(512),v.value) FROM sys.extended_properties v WHERE v.class=1 AND v.major_id=o.object_id AND v.minor_id=0 AND v.name='MS_Description')
             FROM sys.objects o LEFT JOIN sys.parameters ret ON ret.object_id=o.object_id AND ret.parameter_id=0
             WHERE is_ms_shipped=0 AND o.type IN ('P','PC','FN','IF','TF','FS','FT') ORDER BY 1,2"
        } else {
            "SELECT ROUTINE_SCHEMA,ROUTINE_NAME,ROUTINE_TYPE,r.DTD_IDENTIFIER,
                (SELECT GROUP_CONCAT(CONCAT(COALESCE(p.PARAMETER_NAME,''),' ',p.DTD_IDENTIFIER) ORDER BY p.ORDINAL_POSITION SEPARATOR ', ')
                 FROM information_schema.PARAMETERS p WHERE p.SPECIFIC_SCHEMA=r.ROUTINE_SCHEMA AND p.SPECIFIC_NAME=r.SPECIFIC_NAME AND p.ROUTINE_TYPE=r.ROUTINE_TYPE AND p.ORDINAL_POSITION>0),LEFT(r.ROUTINE_COMMENT,512)
             FROM information_schema.ROUTINES r WHERE ROUTINE_SCHEMA=DATABASE() ORDER BY 2 LIMIT 16384"
        };
        let mut out = Symbols {
            path: ns.path,
            items: vec![],
        };
        for r in conn.meta(sql, &[])? {
            out.items.push(Symbol {
                schema: r[0].clone(),
                name: r[1].clone(),
                kind: if r[2] == "PROCEDURE" {
                    SymbolKind::Procedure
                } else {
                    SymbolKind::Function
                },
                result: r[3].clone(),
                signature: r[4].clone(),
                description: r[5].clone(),
                visible: !self.ms(),
            });
        }
        if self.ms() {
            for r in conn.meta(
                "SELECT SCHEMA_NAME(schema_id),name FROM sys.types WHERE is_user_defined=1",
                &[],
            )? {
                out.items.push(Symbol {
                    schema: r[0].clone(),
                    name: r[1].clone(),
                    kind: SymbolKind::Type,
                    signature: String::new(),
                    result: String::new(),
                    description: String::new(),
                    visible: out.path.contains(&r[0]),
                });
            }
        }
        Ok(out)
    }
}

impl Profile {
    pub fn routine_definition(&self, schema: &str, name: &str) -> Result<String> {
        let sql = if self.ms() {
            "SELECT OBJECT_DEFINITION(o.object_id) FROM sys.objects o
             WHERE SCHEMA_NAME(o.schema_id)=@P1 AND o.name=@P2 AND o.type IN ('FN','P','IF','TF')"
        } else {
            "SELECT ROUTINE_DEFINITION FROM information_schema.ROUTINES
             WHERE ROUTINE_SCHEMA=? AND ROUTINE_NAME=? ORDER BY ROUTINE_TYPE"
        };
        Ok(self
            .connect()?
            .meta(sql, &[schema, name])?
            .into_iter()
            .map(|r| r[0].clone())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }
}

impl Profile {
    // Check table and key again in the same transaction that will write it.
    fn verify_target(&self, conn: &mut Session, t: &edit::Target) -> Result<()> {
        let args = [t.schema.as_str(), t.name.as_str()];
        let allowed = if self.ms() {
            "SELECT 1 FROM sys.tables WHERE SCHEMA_NAME(schema_id)=@P1 AND name=@P2 AND is_ms_shipped=0"
        } else {
            "SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?
             AND TABLE_TYPE IN ('BASE TABLE','SYSTEM VERSIONED') AND ENGINE='InnoDB'"
        };
        ensure!(conn.meta(allowed, &args)?.len() == 1, tr::editable_only());
        let meta = conn.meta(&self.column_sql(), &args)?;
        let mut cols = vec![];
        for (i, col) in meta.iter().enumerate() {
            ensure!(
                t.fields
                    .get(i)
                    .is_some_and(|f| f.ty == col[1] && f.generated == (col[5] == "Y")),
                tr::edit_refresh()
            );
            cols.push(col[0].clone());
        }
        let keys = conn
            .meta(if self.ms() { MS_INDEXES } else { MY_INDEXES }, &args)?
            .into_iter()
            .filter(|r| r[1] == "PK" && r[3] != "INCLUDE")
            .map(|r| r[2].clone())
            .collect::<Vec<_>>();
        t.check_shape(&cols, &keys)
    }
    pub(in crate::db) fn apply(&self, plan: &edit::Plan) -> Result<()> {
        use mysql::prelude::Queryable;
        let mut conn = if self.ms() {
            Session::Ms(mssql::Session::open(self, false)?)
        } else {
            self.connect()?
        };
        conn.namespace()?.check(&plan.request)?;
        let t = &plan.target;
        let name = &t.qualified;
        match &mut conn {
            Session::Ms(client) => {
                client.command(
                    "SET LOCK_TIMEOUT 5000; SET XACT_ABORT ON; SET NOCOUNT OFF; BEGIN TRANSACTION;",
                )?;
                client.command(&format!("SELECT TOP (1) 1 FROM {name} WITH (HOLDLOCK)"))?;
            }
            Session::My(db) => {
                db.query_drop(
                    "SET SESSION innodb_lock_wait_timeout=5, SESSION lock_wait_timeout=5",
                )?;
                db.query_drop(
                    "SET SESSION sql_mode=CONCAT_WS(',',NULLIF(@@sql_mode,''),'STRICT_ALL_TABLES')",
                )?;
                db.query_drop("START TRANSACTION READ WRITE")?;
                // Acquire a metadata lock before checking the storage engine.
                db.query_drop(format!("SELECT * FROM {name} LIMIT 0"))?;
            }
        }
        let result = self
            .verify_target(&mut conn, t)
            .and_then(|_| match &mut conn {
                Session::Ms(client) => plan.run(client),
                Session::My(db) => plan.run(db),
            });
        if let Err(e) = result {
            match &mut conn {
                Session::Ms(client) => {
                    let _ = client.command("IF @@TRANCOUNT>0 ROLLBACK TRANSACTION");
                }
                Session::My(db) => {
                    let _ = db.query_drop("ROLLBACK");
                }
            }
            return Err(e);
        }
        match &mut conn {
            Session::Ms(client) => client
                .command("COMMIT TRANSACTION")
                .context(edit::Unconfirmed),
            Session::My(db) => db.query_drop("COMMIT").context(edit::Unconfirmed),
        }
    }
}
