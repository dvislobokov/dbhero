use super::{
    Column, Context, Profile, Result, Script, Snapshot, TableId, create, ensure, indexes, msg,
    mssql,
};
use crate as db;
use dbhero_core::Dialect;

const TABLE: &str = "
    SELECT DB_NAME(),s.name,t.name,t.object_id,CONVERT(varchar(33),t.modify_date,126),
           CASE WHEN DATABASEPROPERTYEX(DB_NAME(),'Updateability')=N'READ_WRITE'
                     AND HAS_PERMS_BY_NAME(QUOTENAME(s.name)+'.'+QUOTENAME(t.name),'OBJECT','ALTER')=1
                THEN 1 ELSE 0 END
    FROM sys.tables t JOIN sys.schemas s ON s.schema_id=t.schema_id
    WHERE s.name=@P1 AND t.name=@P2 AND t.is_ms_shipped=0
      AND t.temporal_type=0 AND t.is_memory_optimized=0 AND t.is_filetable=0 AND t.is_external=0
      AND HAS_PERMS_BY_NAME(QUOTENAME(s.name)+'.'+QUOTENAME(t.name),'OBJECT','SELECT')=1";

const COLUMNS: &str = "
    SELECT c.name,
        CONCAT(t.name, CASE
          WHEN t.name IN ('varchar','char','varbinary','binary','nvarchar','nchar')
          THEN CONCAT('(',CASE WHEN c.max_length=-1 THEN 'max'
                   ELSE CONVERT(varchar(8),c.max_length/CASE WHEN t.name LIKE 'n%' THEN 2 ELSE 1 END) END,')')
          WHEN t.name IN ('decimal','numeric') THEN CONCAT('(',c.precision,',',c.scale,')')
          WHEN t.name IN ('time','datetime2','datetimeoffset') THEN CONCAT('(',c.scale,')')
          WHEN t.name='float' THEN CONCAT('(',c.precision,')') ELSE '' END),
        CONVERT(int,c.is_nullable),dc.definition,dc.name,
        CASE WHEN c.is_identity=1 OR c.is_computed=1 OR c.generated_always_type<>0 OR c.system_type_id=189
                  OR c.is_hidden=1 OR c.is_rowguidcol=1 OR c.is_column_set=1 OR c.is_filestream=1
                  OR c.encryption_type IS NOT NULL OR c.is_masked=1
                  OR (c.default_object_id<>0 AND dc.definition IS NULL) THEN 0 ELSE 1 END,
        CASE WHEN c.is_sparse=0 AND t.is_user_defined=0 AND c.xml_collection_id=0
                  AND (c.collation_name IS NULL OR c.collation_name=CONVERT(nvarchar(128),DATABASEPROPERTYEX(DB_NAME(),'Collation')))
             THEN 1 ELSE 0 END,c.column_id,c.collation_name
    FROM sys.columns c JOIN sys.types t ON c.user_type_id=t.user_type_id
    LEFT JOIN sys.default_constraints dc ON dc.object_id=c.default_object_id
    WHERE c.object_id=CONVERT(int,@P1) ORDER BY c.column_id";

const INDEXES: &str = "
    SELECT i.name,c.name,CONVERT(int,i.is_unique),
        CASE WHEN i.type=2 AND i.is_primary_key=0 AND i.is_unique_constraint=0 AND i.is_hypothetical=0
             AND NOT EXISTS (SELECT 1 FROM sys.foreign_keys fk
                             WHERE fk.referenced_object_id=i.object_id AND fk.key_index_id=i.index_id)
             THEN 1 ELSE 0 END,
        CASE WHEN i.is_primary_key=1 AND ic.is_included_column=0 THEN 1 ELSE 0 END,
        i.index_id,ic.key_ordinal,ic.is_descending_key,ic.is_included_column,i.filter_definition
    FROM sys.indexes i JOIN sys.index_columns ic ON ic.object_id=i.object_id AND ic.index_id=i.index_id
    JOIN sys.columns c ON c.object_id=ic.object_id AND c.column_id=ic.column_id
    WHERE i.object_id=CONVERT(int,@P1) AND i.index_id>0
    ORDER BY i.index_id,ic.is_included_column,ic.key_ordinal,ic.index_column_id";

const DEPENDENCIES: &str = "
    SELECT OBJECT_NAME(f.constraint_object_id),COL_NAME(f.parent_object_id,f.parent_column_id)
      FROM sys.foreign_key_columns f WHERE f.parent_object_id=CONVERT(int,@P1)
    UNION ALL
    SELECT OBJECT_NAME(f.constraint_object_id),COL_NAME(f.referenced_object_id,f.referenced_column_id)
      FROM sys.foreign_key_columns f WHERE f.referenced_object_id=CONVERT(int,@P1)
    UNION ALL
    SELECT name,COL_NAME(parent_object_id,parent_column_id) FROM sys.check_constraints
      WHERE parent_object_id=CONVERT(int,@P1)
    UNION ALL
    SELECT name,NULL FROM sys.triggers WHERE parent_id=CONVERT(int,@P1)";

pub(super) fn read(profile: &Profile, conn: &mut mssql::Session, id: &TableId) -> Result<Snapshot> {
    let table = conn
        .metadata(TABLE, &[&id.schema, &id.name])?
        .into_iter()
        .next()
        .context(msg::unsupported())?;
    ensure!(
        table[0] == profile.options.database && table[1] == id.schema && table[2] == id.name,
        msg::stale()
    );
    let mut snapshot = Snapshot::new(Dialect::Ms, id, table[5] == "1");
    snapshot.can_primary = snapshot.can_alter;
    let args = [table[3].as_str()];
    snapshot.revision.extend_from_slice(&table[3..5]);
    for row in conn.metadata(COLUMNS, &args)? {
        let ordinary = row[5] == "1";
        if !row[4].is_empty() {
            snapshot.defaults.insert(row[0].clone(), row[4].clone());
        }
        snapshot.columns.push(Column {
            name: row[0].clone(),
            data_type: row[1].clone(),
            not_null: row[2] == "0",
            default: row[3].clone(),
            can_rename: ordinary,
            can_drop: ordinary,
            can_modify: ordinary
                && row[6] == "1"
                && db::create::ddl_type(Dialect::Ms, false, &row[1]).is_ok(),
            can_default: ordinary,
            ..Default::default()
        });
        snapshot.revision.extend(row.into_iter().skip(7));
    }
    ensure!(!snapshot.columns.is_empty(), msg::unsupported());
    indexes(&mut snapshot, conn.metadata(INDEXES, &args)?);
    for row in conn.metadata(DEPENDENCIES, &args)? {
        snapshot.protect(&row[1], &row[0]);
    }
    Ok(snapshot)
}

pub(super) fn apply(profile: &Profile, old: &Snapshot, script: &Script) -> Result<()> {
    let mut conn = mssql::Session::for_create(profile)?;
    let lock = format!(
        "SELECT TOP (1) 1 FROM {} WITH (TABLOCKX,HOLDLOCK);",
        old.table()?
    );
    let mut verify = true;
    create::transaction(script.commands(), |sql| {
        // Run preflight as part of the first command so the shared helper
        // also rolls back a failed lock or a stale definition.
        let result = (|| {
            if sql != create::BEGIN && verify {
                verify = false;
                conn.command(&lock)?;
                old.verify(read(profile, &mut conn, &old.id)?)?;
            }
            conn.command(sql)
        })();
        if sql != create::COMMIT
            && result
                .as_ref()
                .is_err_and(|e| e.is::<tokio::time::error::Elapsed>())
        {
            conn.cancel_ddl();
        }
        result
    })
}
