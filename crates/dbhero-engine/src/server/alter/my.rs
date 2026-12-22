use super::{
    Column, Context, Profile, Result, Script, Snapshot, TableId, create, ensure, indexes, literal,
    maria, msg,
};
use crate as db;
use dbhero_core::Dialect;
use mysql::{Conn, prelude::Queryable};

type Version = Option<(u16, u16, u16)>;

const TABLE: &str = "
    SELECT TABLE_NAME,TABLE_COLLATION,CAST(CREATE_TIME AS CHAR),CREATE_OPTIONS
    FROM information_schema.TABLES
    WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=?
      AND TABLE_TYPE='BASE TABLE' AND ENGINE='InnoDB'";

const COLUMNS: &str = "
    SELECT COLUMN_NAME,COLUMN_TYPE,IS_NULLABLE,COLUMN_DEFAULT,COLUMN_DEFAULT IS NULL,
           DATA_TYPE,EXTRA,COLUMN_COMMENT,COLLATION_NAME,GENERATION_EXPRESSION
    FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=?
    ORDER BY ORDINAL_POSITION";

const INDEXES: &str = "
    SELECT INDEX_NAME,COALESCE(COLUMN_NAME,'…'),IF(NON_UNIQUE=0,1,0),
           IF(INDEX_NAME<>'PRIMARY' AND INDEX_TYPE='BTREE',1,0),
           IF(INDEX_NAME='PRIMARY',1,0),INDEX_TYPE,SUB_PART,COLLATION,INDEX_COMMENT
    FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=?
    ORDER BY INDEX_NAME,SEQ_IN_INDEX";

const FOREIGN_KEYS: &str = "
    SELECT CONSTRAINT_NAME,COLUMN_NAME,REFERENCED_TABLE_NAME,REFERENCED_COLUMN_NAME
    FROM information_schema.KEY_COLUMN_USAGE
    WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=? AND REFERENCED_TABLE_NAME IS NOT NULL
    UNION ALL
    SELECT CONSTRAINT_NAME,REFERENCED_COLUMN_NAME,TABLE_NAME,COLUMN_NAME
    FROM information_schema.KEY_COLUMN_USAGE
    WHERE REFERENCED_TABLE_SCHEMA=DATABASE() AND REFERENCED_TABLE_NAME=?
    ORDER BY 1,2,3,4";

fn privileges(conn: &mut Conn, snapshot: &mut Snapshot, version: Version) -> Result<()> {
    // Restrict visible grants to the current account and active roles. The
    // prepared ALTER is still authorized by the server, including any DENY
    // or partial revokes not represented by these catalog views.
    let roles = if snapshot.dialect == Dialect::Maria {
        " OR REPLACE(grantee,CHAR(39),'') IN (SELECT ROLE_NAME FROM information_schema.ENABLED_ROLES)"
    } else if version >= Some((8, 0, 0)) {
        " OR REPLACE(grantee,CHAR(39),'') IN
            (SELECT CONCAT(ROLE_NAME,'@',ROLE_HOST) FROM information_schema.ENABLED_ROLES)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT DISTINCT privilege_type FROM (
        SELECT grantee,privilege_type FROM information_schema.USER_PRIVILEGES
        UNION ALL
        SELECT grantee,privilege_type FROM information_schema.SCHEMA_PRIVILEGES
         WHERE table_schema=DATABASE() OR DATABASE() LIKE table_schema
        UNION ALL
        SELECT grantee,privilege_type FROM information_schema.TABLE_PRIVILEGES
         WHERE table_schema=DATABASE() AND table_name=?
        ) AS permissions WHERE REPLACE(grantee,CHAR(39),'')=CURRENT_USER(){roles}"
    );
    let rows = maria::metadata(conn, &sql, &[&snapshot.id.name])?;
    let has = |p: &str| rows.iter().any(|r| r[0] == p);
    let create = has("CREATE") && has("INSERT");
    snapshot.can_alter = has("ALTER") && (snapshot.dialect == Dialect::Maria || create);
    snapshot.can_index = snapshot.can_alter && has("INDEX");
    snapshot.can_primary = snapshot.can_alter;
    snapshot.can_rename = snapshot.can_alter && create && has("DROP");
    Ok(())
}

fn default_sql(d: Dialect, row: &[String]) -> String {
    let value = &row[3];
    if row[4] == "1" || d == Dialect::Maria && value == "NULL" {
        return String::new();
    }
    // MariaDB includes the quotes on literals. MySQL returns string values
    // without quotes and flags expressions separately in EXTRA.
    if d == Dialect::Maria || row[6].contains("DEFAULT_GENERATED") {
        return value.clone();
    }
    match row[5].as_str() {
        "int" | "bigint" | "smallint" | "tinyint" | "mediumint" | "decimal" | "float"
        | "double" | "bit" | "year" => value.clone(),
        "timestamp" | "datetime" if value.starts_with("CURRENT_TIMESTAMP") => value.clone(),
        _ => format!("'{}'", value.replace('\'', "''")),
    }
}

pub(super) fn read(
    profile: &Profile,
    conn: &mut Conn,
    id: &TableId,
    version: Version,
) -> Result<Snapshot> {
    ensure!(id.schema == profile.options.database, msg::stale());
    let dialect = profile.engine.dialect();
    let mut snapshot = Snapshot::new(dialect, id, false);
    let args = [id.name.as_str()];
    let table = maria::metadata(conn, TABLE, &args)?
        .into_iter()
        .next()
        .context(msg::unsupported())?;
    ensure!(table[0] == id.name, msg::stale());
    snapshot.revision.extend_from_slice(&table[1..]);
    privileges(conn, &mut snapshot, version)?;
    let rename = version
        >= Some(if dialect == Dialect::Maria {
            (10, 5, 3)
        } else {
            (8, 0, 0)
        });

    for row in maria::metadata(conn, COLUMNS, &args)? {
        let default = default_sql(dialect, &row);
        let ordinary = row[9].is_empty() && !row[6].to_ascii_lowercase().contains("auto_increment");
        // Omitting e.g. a comment, ON UPDATE or a nonstandard collation
        // from MODIFY would silently discard it. Leave such columns intact.
        let simple = ordinary
            && row[6].is_empty()
            && row[7].is_empty()
            && (row[8].is_empty() || row[8] == table[1])
            && !matches!(
                row[5].as_str(),
                "timestamp"
                    | "geometry"
                    | "point"
                    | "linestring"
                    | "polygon"
                    | "multipoint"
                    | "multilinestring"
                    | "multipolygon"
                    | "geometrycollection"
            )
            && (default.is_empty() || literal(dialect, &default).is_ok())
            && db::create::ddl_type(dialect, false, &row[1]).is_ok();
        snapshot.columns.push(Column {
            name: row[0].clone(),
            data_type: row[1].clone(),
            not_null: row[2] == "NO",
            default,
            can_rename: ordinary && rename,
            can_drop: ordinary && !row[6].to_ascii_uppercase().contains("INVISIBLE"),
            can_modify: simple,
            can_default: ordinary,
            ..Default::default()
        });
        snapshot.revision.extend(row.into_iter().skip(6));
    }
    ensure!(!snapshot.columns.is_empty(), msg::unsupported());
    indexes(&mut snapshot, maria::metadata(conn, INDEXES, &args)?);
    for row in maria::metadata(conn, FOREIGN_KEYS, &[&id.name, &id.name])? {
        snapshot.protect(&row[1], &row[0]);
        for index in &mut snapshot.indexes {
            if index.columns.first() == Some(&row[1]) {
                index.can_drop = false;
            }
        }
        snapshot.revision.extend(row);
    }
    Ok(snapshot)
}

fn error(e: mysql::Error, submitted: bool) -> anyhow::Error {
    if matches!(&e, mysql::Error::MySqlError(err) if matches!(err.code, 1044 | 1142 | 1143 | 1227))
    {
        return anyhow::Error::new(e).context(msg::mysql_denied());
    }
    create::mysql_error(e, submitted)
}

pub(super) fn apply(profile: &Profile, old: &Snapshot, script: &Script) -> Result<()> {
    let [sql] = script.commands() else {
        anyhow::bail!(msg::unsupported());
    };
    let (mut conn, version) = profile.mysql_ddl_session()?;
    ensure!(profile.options.database == old.id.schema, msg::stale());
    conn.query_drop(
        "SET SESSION lock_wait_timeout=5, SESSION innodb_lock_wait_timeout=5,
             SESSION foreign_key_checks=1, SESSION unique_checks=1,
             SESSION sql_mode=CONCAT_WS(',',NULLIF(@@sql_mode,''),'STRICT_ALL_TABLES','NO_ENGINE_SUBSTITUTION')",
    )?;
    if old.dialect == Dialect::Maria {
        conn.query_drop("SET SESSION check_constraint_checks=ON")?;
    }
    // DDL implicitly commits. A session-scoped named lock serializes DB Hero
    // submissions across the recheck and commit, including on MariaDB. It
    // cannot exclude unrelated clients. Closing this connection releases it.
    let locked: Option<i64> = conn.exec_first(
        "SELECT COALESCE(GET_LOCK(SHA2(CONCAT('dbhero:alter:',DATABASE(),CHAR(0),?),256),5),0)",
        (&old.id.name,),
    )?;
    ensure!(locked == Some(1), msg::mysql_lock());
    let ddl = conn.prep(sql).map_err(|e| error(e, false))?;
    ensure!(ddl.num_params() == 0, msg::unsupported());
    old.verify(read(profile, &mut conn, &old.id, version)?)?;
    // Submit exactly once. A transport failure here is an unconfirmed commit.
    conn.exec_drop(ddl, ()).map_err(|e| error(e, true))
}
