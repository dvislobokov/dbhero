//! SQL Server exposes module text but no CREATE TABLE text. Build logical DDL
//! from the same ordered catalog rows used by the structure inspector.
use super::*;
use std::fmt::Write as _;

fn q(value: &str) -> String {
    Dialect::Ms.ident(value, true)
}
fn full(schema: &str, name: &str) -> String {
    format!("{}.{}", q(schema), q(name))
}

type Row = Vec<String>;

fn column(row: &Row) -> Option<String> {
    let name = q(&row[0]);
    if row[18] == "Y" {
        return None; // encrypted, hidden, generated period, FILESTREAM or typed XML
    }
    if row[9] == "1" {
        if row[10].is_empty() {
            return None;
        }
        let persisted = if row[11] == "1" { " PERSISTED" } else { "" };
        return Some(format!("{name} AS {}{persisted}", row[10]));
    }
    let mut def = format!("{name} {}", row[1]);
    if !row[7].is_empty() {
        write!(def, " COLLATE {}", row[7]).ok()?;
    }
    if row[16] == "1" {
        def.push_str(" ROWGUIDCOL");
    }
    if row[17] == "1" {
        def.push_str(" SPARSE");
    }
    if row[12] == "1" {
        if row[13].is_empty() || row[14].is_empty() {
            return None;
        }
        write!(def, " IDENTITY({},{})", row[13], row[14]).ok()?;
        if row[15] == "1" {
            def.push_str(" NOT FOR REPLICATION");
        }
    }
    def.push_str(if row[2].is_empty() {
        " NULL"
    } else {
        " NOT NULL"
    });
    if row[12] != "1" && row[6] == "Y" {
        if row[3].is_empty() || row[8].is_empty() {
            return None;
        }
        write!(def, " CONSTRAINT {} DEFAULT {}", q(&row[8]), row[3]).ok()?;
    }
    Some(def)
}

fn constraint(
    sql: &mut String,
    table: &str,
    name: &str,
    body: &str,
    untrusted: &str,
    disabled: &str,
) {
    let name = q(name);
    let check = if untrusted == "1" { "NOCHECK" } else { "CHECK" };
    let _ = write!(
        sql,
        "\n\nALTER TABLE {table} WITH {check} ADD CONSTRAINT {name} {body};"
    );
    if disabled == "1" {
        let _ = write!(sql, "\nALTER TABLE {table} NOCHECK CONSTRAINT {name};");
    }
}

pub(super) fn table(
    t: &Table,
    columns: &[Row],
    indexes: &[Row],
    foreign: &[Row],
    checks: &[Row],
) -> Option<String> {
    if columns.is_empty() {
        return None;
    }
    let target = full(&t.schema, &t.name);
    let mut parts = columns.iter().map(column).collect::<Option<Vec<_>>>()?;
    let mut extra = String::new();
    let mut disabled = String::new();
    for index in indexes.chunk_by(|a, b| a[0] == b[0]) {
        let r = &index[0];
        let name = q(&r[0]);
        let structure = &r[4];
        if !matches!(structure.as_str(), "CLUSTERED" | "NONCLUSTERED")
            || (r[7] == "1" && r[6].is_empty())
        {
            return None;
        }
        let mut keys = vec![];
        let mut include = vec![];
        for item in index {
            let field = q(&item[2]);
            match item[3].as_str() {
                "DESC" => keys.push(format!("{field} DESC")),
                "INCLUDE" => include.push(field),
                _ => keys.push(field),
            }
        }
        let keys = keys.join(", ");
        if r[1] == "PK" || r[5] == "1" {
            let kind = if r[1] == "PK" {
                "PRIMARY KEY"
            } else {
                "UNIQUE"
            };
            parts.push(format!("CONSTRAINT {name} {kind} {structure} ({keys})"));
        } else {
            let unique = if r[1] == "UNIQUE" { "UNIQUE " } else { "" };
            write!(
                extra,
                "\n\nCREATE {unique}{structure} INDEX {name} ON {target} ({keys})"
            )
            .ok()?;
            if !include.is_empty() {
                write!(extra, " INCLUDE ({})", include.join(", ")).ok()?;
            }
            if !r[6].is_empty() {
                write!(extra, " WHERE {}", r[6]).ok()?;
            }
            extra.push(';');
        }
        if r[8] == "1" {
            write!(disabled, "\nALTER INDEX {name} ON {target} DISABLE;").ok()?;
        }
    }
    let mut sql = format!(
        "CREATE TABLE {target} (\n    {}\n);{extra}",
        parts.join(",\n    ")
    );
    for r in checks {
        if r[1].is_empty() {
            return None;
        }
        let replication = if r[2] == "1" {
            " NOT FOR REPLICATION"
        } else {
            ""
        };
        constraint(
            &mut sql,
            &target,
            &r[0],
            &format!("CHECK{replication} {}", r[1]),
            &r[3],
            &r[4],
        );
    }
    // Incoming references are owned by another table. Never script them here.
    for rows in foreign.chunk_by(|a, b| a[0..3] == b[0..3]) {
        let r = &rows[0];
        if r[1] != t.schema || r[2] != t.name {
            continue;
        }
        let names = |i: usize| rows.iter().map(|f| q(&f[i])).collect::<Vec<_>>().join(", ");
        let mut body = format!(
            "FOREIGN KEY ({}) REFERENCES {} ({})",
            names(3),
            full(&r[4], &r[5]),
            names(6)
        );
        for (event, action) in [("DELETE", &r[7]), ("UPDATE", &r[8])] {
            if action != "NO_ACTION" {
                write!(body, " ON {event} {}", action.replace('_', " ")).ok()?;
            }
        }
        if r[9] == "1" {
            body.push_str(" NOT FOR REPLICATION");
        }
        constraint(&mut sql, &target, &r[0], &body, &r[10], &r[11]);
    }
    sql.push_str(&disabled);
    Some(sql)
}

impl Profile {
    pub fn ms_object_script(
        &self,
        schema: &str,
        name: &str,
        kind: catalog::Category,
    ) -> Result<String> {
        use catalog::Category::*;
        ensure!(self.engine == Engine::Ms, tr::driver_unavailable());
        let target = full(schema, name);
        let sql = match kind {
            Procedures | Functions => return self.routine_definition(schema,name),
            Synonyms => "SELECT base_object_name FROM sys.synonyms WHERE SCHEMA_NAME(schema_id)=@P1 AND name=@P2",
            Sequences => "SELECT TYPE_NAME(user_type_id), CONVERT(nvarchar(128),start_value), CONVERT(nvarchar(128),increment),
                CONVERT(nvarchar(128),minimum_value),CONVERT(nvarchar(128),maximum_value),
                CONVERT(int,is_cycling),CONVERT(int,is_cached),cache_size,precision
                FROM sys.sequences WHERE SCHEMA_NAME(schema_id)=@P1 AND name=@P2",
            Types => "SELECT CONCAT(TYPE_NAME(system_type_id),CASE WHEN TYPE_NAME(system_type_id) IN ('char','varchar','nchar','nvarchar','binary','varbinary')
                THEN CONCAT('(',CASE WHEN max_length=-1 THEN 'max' ELSE CONVERT(varchar(8),max_length/CASE WHEN TYPE_NAME(system_type_id) LIKE 'n%' THEN 2 ELSE 1 END) END,')')
                WHEN TYPE_NAME(system_type_id) IN ('decimal','numeric') THEN CONCAT('(',precision,',',scale,')')
                WHEN TYPE_NAME(system_type_id) IN ('time','datetime2','datetimeoffset') THEN CONCAT('(',scale,')')
                ELSE '' END),CONVERT(int,is_nullable) FROM sys.types WHERE SCHEMA_NAME(schema_id)=@P1 AND name=@P2
                AND is_user_defined=1 AND is_table_type=0 AND is_assembly_type=0",
            _ => bail!(tr::ms_no_script()),
        };
        let row = self
            .connect()?
            .meta(sql, &[schema, name])?
            .into_iter()
            .next()
            .context(tr::ms_no_script())?;
        ensure!(!row[0].is_empty(), tr::ms_no_script());
        Ok(match kind {
            Synonyms => format!("CREATE SYNONYM {target} FOR {};", row[0]),
            Types => format!(
                "CREATE TYPE {target} FROM {} {};",
                row[0],
                if row[1] == "1" { "NULL" } else { "NOT NULL" }
            ),
            Sequences => {
                let mut ty = row[0].clone();
                if matches!(ty.as_str(), "numeric" | "decimal") {
                    write!(ty, "({},0)", row[8])?;
                }
                let cycle = if row[5] == "1" { "CYCLE" } else { "NO CYCLE" };
                let cache = if row[6] == "0" {
                    "NO CACHE".into()
                } else if row[7].is_empty() {
                    "CACHE".into()
                } else {
                    format!("CACHE {}", row[7])
                };
                format!(
                    "CREATE SEQUENCE {target} AS {ty}\n    START WITH {} INCREMENT BY {}\n    MINVALUE {} MAXVALUE {}\n    {cycle} {cache};",
                    row[1], row[2], row[3], row[4]
                )
            }
            _ => unreachable!(),
        })
    }
}
