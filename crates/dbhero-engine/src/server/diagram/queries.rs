//! Only the number of parameter slots and the fixed result caps are interpolated.
//! No identifier or other string supplied by the catalog is part of the SQL.
use super::{MAX_COLUMNS, MAX_PARTS};

pub(super) struct Queries {
    pub columns: String,
    pub keys: String,
    pub links: String,
}

pub(super) fn mssql(count: usize) -> Queries {
    let values = (0..count)
        .map(|n| format!("(@P{},@P{})", 2 * n + 1, 2 * n + 2))
        .collect::<Vec<_>>()
        .join(",");
    let prefix = format!(
        "WITH wanted AS (
             SELECT v.ns, v.tbl FROM (VALUES {values}) v(ns,tbl)
         ), visible AS (
             SELECT t.object_id, s.name AS ns, t.name AS tbl
             FROM sys.tables t JOIN sys.schemas s ON s.schema_id=t.schema_id
             WHERE t.is_ms_shipped=0
               AND HAS_PERMS_BY_NAME(QUOTENAME(s.name)+N'.'+QUOTENAME(t.name),'OBJECT','SELECT')=1
         )"
    );
    let columns = format!(
        "{prefix}
         SELECT TOP ({limit}) v.ns,v.tbl,c.name,
             CASE WHEN ty.is_user_defined=1
                  THEN CONCAT(QUOTENAME(SCHEMA_NAME(ty.schema_id)),N'.',QUOTENAME(ty.name))
                  ELSE CONCAT(ty.name,
                      CASE WHEN ty.name IN ('varchar','char','varbinary','binary','nvarchar','nchar')
                           THEN CONCAT('(',CASE WHEN c.max_length=-1 THEN 'max'
                                     ELSE CONVERT(varchar(8),c.max_length/
                                          CASE WHEN ty.name IN ('nvarchar','nchar') THEN 2 ELSE 1 END) END,')')
                           WHEN ty.name IN ('decimal','numeric') THEN CONCAT('(',c.precision,',',c.scale,')')
                           WHEN ty.name IN ('datetime2','datetimeoffset','time') THEN CONCAT('(',c.scale,')')
                           WHEN ty.name='float' THEN CONCAT('(',c.precision,')')
                           ELSE '' END)
                  END,
             CASE WHEN c.is_nullable=1 THEN 1 ELSE 0 END,0
         FROM visible v JOIN sys.columns c ON c.object_id=v.object_id
         JOIN sys.types ty ON ty.user_type_id=c.user_type_id
         WHERE EXISTS (SELECT 1 FROM wanted w WHERE w.ns=v.ns AND w.tbl=v.tbl)
         ORDER BY v.ns,v.tbl,c.column_id",
        limit = MAX_COLUMNS + 1
    );
    // Included and implicitly appended clustering/partition columns do not
    // participate in the unique key. A filtered index is not a table-wide key.
    let keys = format!(
        "{prefix}
         SELECT TOP ({limit}) v.ns,v.tbl,i.name,
             CASE WHEN i.is_primary_key=1 THEN 1 ELSE 0 END,ic.key_ordinal,c.name
         FROM visible v JOIN sys.indexes i ON i.object_id=v.object_id
         JOIN sys.index_columns ic ON ic.object_id=i.object_id AND ic.index_id=i.index_id
         JOIN sys.columns c ON c.object_id=ic.object_id AND c.column_id=ic.column_id
         WHERE EXISTS (SELECT 1 FROM wanted w WHERE w.ns=v.ns AND w.tbl=v.tbl)
           AND i.is_unique=1 AND i.is_disabled=0 AND i.is_hypothetical=0 AND i.has_filter=0
           AND ic.is_included_column=0 AND ic.key_ordinal>0
         ORDER BY i.is_primary_key DESC,v.ns,v.tbl,i.index_id,ic.key_ordinal",
        limit = MAX_PARTS + 1
    );
    let links = format!(
        "{prefix}
         SELECT TOP ({limit}) src.ns,src.tbl,fk.name,dst.ns,dst.tbl,
             f.constraint_column_id,sc.name,dc.name
         FROM sys.foreign_keys fk
         JOIN sys.foreign_key_columns f ON f.constraint_object_id=fk.object_id
         JOIN visible src ON src.object_id=f.parent_object_id
         JOIN visible dst ON dst.object_id=f.referenced_object_id
         JOIN sys.columns sc ON sc.object_id=src.object_id AND sc.column_id=f.parent_column_id
         JOIN sys.columns dc ON dc.object_id=dst.object_id AND dc.column_id=f.referenced_column_id
         WHERE EXISTS (SELECT 1 FROM wanted w WHERE (w.ns=src.ns AND w.tbl=src.tbl)
                                                OR (w.ns=dst.ns AND w.tbl=dst.tbl))
         ORDER BY src.ns,src.tbl,fk.object_id,f.constraint_column_id",
        limit = MAX_PARTS + 1
    );
    Queries {
        columns,
        keys,
        links,
    }
}

pub(super) fn mysql(count: usize) -> Queries {
    let pairs = std::iter::repeat_n("(?,?)", count)
        .collect::<Vec<_>>()
        .join(",");
    // COLUMN_TYPE includes length, precision, scale and signedness. Bound very
    // long ENUM/SET declarations before they leave the server.
    let columns = format!(
        "SELECT c.TABLE_SCHEMA,c.TABLE_NAME,c.COLUMN_NAME,
             IF(CHAR_LENGTH(c.COLUMN_TYPE)>512,CONCAT(LEFT(c.COLUMN_TYPE,509),'...'),c.COLUMN_TYPE),
             IF(c.IS_NULLABLE='YES',1,0),IF(CHAR_LENGTH(c.COLUMN_TYPE)>512,1,0)
         FROM information_schema.COLUMNS c
         JOIN information_schema.TABLES t ON t.TABLE_SCHEMA=CAST(c.TABLE_SCHEMA AS BINARY)
                                         AND t.TABLE_NAME=CAST(c.TABLE_NAME AS BINARY)
         WHERE (c.TABLE_SCHEMA,c.TABLE_NAME) IN ({pairs})
           AND t.TABLE_TYPE IN ('BASE TABLE','SYSTEM VERSIONED')
           AND FIND_IN_SET('select',LOWER(c.PRIVILEGES))>0
         ORDER BY CAST(c.TABLE_SCHEMA AS BINARY),CAST(c.TABLE_NAME AS BINARY),c.ORDINAL_POSITION
         LIMIT {limit}",
        limit = MAX_COLUMNS + 1
    );
    // Preserve rows with expression or prefix parts as NULL so that the
    // decoder rejects the whole key rather than declaring a subset unique.
    let keys = format!(
        "SELECT s.TABLE_SCHEMA,s.TABLE_NAME,s.INDEX_NAME,
             IF(s.INDEX_NAME='PRIMARY',1,0),s.SEQ_IN_INDEX,
             IF(s.SUB_PART IS NULL,s.COLUMN_NAME,NULL)
         FROM information_schema.STATISTICS s
         WHERE (s.TABLE_SCHEMA,s.TABLE_NAME) IN ({pairs}) AND s.NON_UNIQUE=0
         ORDER BY (s.INDEX_NAME='PRIMARY') DESC,CAST(s.TABLE_SCHEMA AS BINARY),
                  CAST(s.TABLE_NAME AS BINARY),s.INDEX_NAME,s.SEQ_IN_INDEX
         LIMIT {limit}",
        limit = MAX_PARTS + 1
    );
    // Keep both sides for single-table diagrams. A missing or unreadable
    // column becomes NULL and invalidates the entire composite relationship.
    let links = format!(
        "SELECT f.TABLE_SCHEMA,f.TABLE_NAME,f.CONSTRAINT_NAME,
             f.REFERENCED_TABLE_SCHEMA,f.REFERENCED_TABLE_NAME,f.ORDINAL_POSITION,
             sc.COLUMN_NAME,dc.COLUMN_NAME
         FROM information_schema.KEY_COLUMN_USAGE f
         LEFT JOIN information_schema.COLUMNS sc ON sc.TABLE_SCHEMA=CAST(f.TABLE_SCHEMA AS BINARY)
             AND sc.TABLE_NAME=CAST(f.TABLE_NAME AS BINARY) AND sc.COLUMN_NAME=f.COLUMN_NAME
             AND FIND_IN_SET('select',LOWER(sc.PRIVILEGES))>0
         LEFT JOIN information_schema.COLUMNS dc ON dc.TABLE_SCHEMA=CAST(f.REFERENCED_TABLE_SCHEMA AS BINARY)
             AND dc.TABLE_NAME=CAST(f.REFERENCED_TABLE_NAME AS BINARY) AND dc.COLUMN_NAME=f.REFERENCED_COLUMN_NAME
             AND FIND_IN_SET('select',LOWER(dc.PRIVILEGES))>0
         WHERE f.REFERENCED_TABLE_NAME IS NOT NULL
           AND ((f.TABLE_SCHEMA,f.TABLE_NAME) IN ({pairs}) OR
                (f.REFERENCED_TABLE_SCHEMA,f.REFERENCED_TABLE_NAME) IN ({pairs}))
         ORDER BY CAST(f.TABLE_SCHEMA AS BINARY),CAST(f.TABLE_NAME AS BINARY),
                  f.CONSTRAINT_NAME,f.ORDINAL_POSITION
         LIMIT {limit}",
        limit = MAX_PARTS + 1
    );
    Queries {
        columns,
        keys,
        links,
    }
}
