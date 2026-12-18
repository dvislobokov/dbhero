//! Data types are a small grammar, not arbitrary SQL. Numeric parameters,
//! UNSIGNED, MAX and ENUM/SET members have separate bounded parsers.
use super::{Design, Dialect, msg};
use Dialect::{Maria, Ms, Sqlite};
use anyhow::{Result, ensure};
use sqlparser::tokenizer::{Token, Tokenizer, Whitespace};

pub(in crate::db::create) fn column_type(d: &Design, raw: &str, identity: bool) -> Result<String> {
    let input = raw.trim();
    let dialect = d.dialect;
    let invalid = msg::portable_type(dialect.label());
    ensure!(
        input.len() <= 16_384 && !input.contains('\0'),
        invalid.clone()
    );
    let upper = input.to_ascii_uppercase();
    if d.strict {
        ensure!(
            matches!(
                upper.as_str(),
                "INT" | "INTEGER" | "TEXT" | "REAL" | "BLOB" | "ANY"
            ),
            msg::strict_type()
        );
    }
    let unsigned = dialect.mysql() && upper.ends_with(" UNSIGNED");
    let ty = if unsigned {
        upper[..upper.len() - 9].trim_end()
    } else {
        &upper
    };
    let (base, args) = if let Some((base, rest)) = ty.split_once('(') {
        ensure!(rest.ends_with(')'), invalid.clone());
        (base.trim_end(), Some(&rest[..rest.len() - 1]))
    } else {
        (ty, None)
    };
    if dialect.mysql() && matches!(base, "ENUM" | "SET") && !identity && !unsigned {
        let Some((_, values)) = input.split_once('(') else {
            anyhow::bail!(invalid);
        };
        let Some(values) = values.strip_suffix(')') else {
            anyhow::bail!(invalid);
        };
        ensure!(!values.contains('\\'), msg::mysql_literal());
        // Parse each member as a single string. Re-encode quotes explicitly.
        let mut members = Vec::new();
        let mut need_member = true;
        for token in Tokenizer::new(&super::MySqlDdl, values)
            .tokenize()
            .map_err(|_| anyhow::anyhow!(invalid.clone()))?
        {
            match token {
                Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab) => {}
                Token::SingleQuotedString(s) if need_member => {
                    members.push(format!("'{}'", s.replace('\'', "''")));
                    need_member = false;
                }
                Token::Comma if !need_member => need_member = true,
                _ => anyhow::bail!(invalid),
            }
        }
        ensure!(!need_member, invalid.clone());
        return Ok(format!("{base}({})", members.join(", ")));
    }
    let max = dialect == Ms && args.is_some_and(|s| s.trim() == "MAX");
    let mut sizes = Vec::new();
    if let Some(args) = args
        && !max
    {
        for n in args.split(',').map(str::trim) {
            ensure!(
                sizes.len() < 2 && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()),
                invalid.clone()
            );
            let Ok(size) = n.parse::<u32>() else {
                anyhow::bail!(invalid)
            };
            sizes.push(size)
        }
    }
    let sizes = sizes.as_slice();
    let integer = matches!(base, "INT" | "INTEGER" | "BIGINT" | "SMALLINT" | "TINYINT");
    let decimal = matches!(base, "DEC" | "DECIMAL" | "NUMERIC");
    let decimal_size = |prec, scale| match sizes {
        [] => true,
        [p] => (1..=prec).contains(p),
        [p, s] => (1..=prec).contains(p) && s <= p && *s <= scale,
        _ => false,
    };
    let valid = match dialect {
        Sqlite => {
            if identity {
                ensure!(
                    base == "INTEGER" && args.is_none() && !d.without_rowid,
                    msg::sqlite_identity()
                );
            }
            (integer
                || decimal
                || matches!(
                    base,
                    "ANY"
                        | "INT2"
                        | "INT8"
                        | "INT64"
                        | "MEDIUMINT"
                        | "UNSIGNED BIG INT"
                        | "REAL"
                        | "DOUBLE"
                        | "DOUBLE PRECISION"
                        | "FLOAT"
                        | "TEXT"
                        | "STRING"
                        | "CHAR"
                        | "CHARACTER"
                        | "CHARACTER VARYING"
                        | "VARCHAR"
                        | "VARYING CHARACTER"
                        | "NCHAR"
                        | "NATIVE CHARACTER"
                        | "NVARCHAR"
                        | "CLOB"
                        | "BLOB"
                        | "BOOLEAN"
                        | "BOOL"
                        | "DATE"
                        | "TIME"
                        | "DATETIME"
                        | "TIMESTAMP"
                        | "JSON"
                        | "JSONB"
                        | "UUID"
                ))
                && sizes.len() <= 2
        }
        Ms => {
            if identity {
                ensure!(
                    integer || decimal && sizes.get(1).copied().unwrap_or_default() == 0,
                    msg::ms_identity()
                )
            }
            if max {
                matches!(base, "VARCHAR" | "NVARCHAR" | "VARBINARY")
            } else if decimal {
                decimal_size(38, 38)
            } else {
                match base {
                    "CHAR" | "VARCHAR" | "BINARY" | "VARBINARY" => matches!(sizes, [] | [1..=8000]),
                    "NCHAR" | "NVARCHAR" => matches!(sizes, [] | [1..=4000]),
                    "FLOAT" => matches!(sizes, [] | [1..=53]),
                    "TIME" | "DATETIME2" | "DATETIMEOFFSET" => matches!(sizes, [] | [0..=7]),
                    _ => {
                        args.is_none()
                            && (integer
                                || matches!(
                                    base,
                                    "BIT"
                                        | "MONEY"
                                        | "SMALLMONEY"
                                        | "REAL"
                                        | "DOUBLE PRECISION"
                                        | "DATE"
                                        | "DATETIME"
                                        | "SMALLDATETIME"
                                        | "TEXT"
                                        | "NTEXT"
                                        | "IMAGE"
                                        | "UNIQUEIDENTIFIER"
                                        | "XML"
                                        | "SQL_VARIANT"
                                        | "TIMESTAMP"
                                        | "ROWVERSION"
                                        | "HIERARCHYID"
                                        | "GEOGRAPHY"
                                        | "GEOMETRY"
                                        | "SYSNAME"
                                ))
                    }
                }
            }
        }
        Dialect::Mysql | Maria => {
            let integer = integer || base == "MEDIUMINT";
            let float = matches!(base, "REAL" | "DOUBLE" | "DOUBLE PRECISION" | "FLOAT");
            if identity {
                ensure!(integer, msg::my_identity())
            }
            ensure!(!unsigned || integer || decimal || float, invalid.clone());
            if decimal {
                decimal_size(65, if dialect == Maria { 38 } else { 30 })
            } else if integer {
                matches!(sizes, [] | [1..=255])
            } else if float {
                matches!(sizes, [] | [1..=53] | [1..=255, 0..=30])
            } else {
                match base {
                    "CHAR" | "NCHAR" | "BINARY" => matches!(sizes, [] | [0..=255]),
                    "VARCHAR" | "NVARCHAR" | "VARBINARY" => matches!(sizes, [1..=65535]),
                    "BIT" => matches!(sizes, [] | [1..=64]),
                    "DATETIME" | "TIME" | "TIMESTAMP" => matches!(sizes, [] | [0..=6]),
                    "YEAR" => matches!(sizes, [] | [4]),
                    "BLOB" | "TEXT" => matches!(sizes, [] | [_]),
                    "UUID" | "INET4" | "INET6" => dialect == Maria && args.is_none(),
                    _ => {
                        args.is_none()
                            && matches!(
                                base,
                                "BOOLEAN"
                                    | "BOOL"
                                    | "DATE"
                                    | "JSON"
                                    | "TINYTEXT"
                                    | "MEDIUMTEXT"
                                    | "LONGTEXT"
                                    | "TINYBLOB"
                                    | "MEDIUMBLOB"
                                    | "LONGBLOB"
                                    | "GEOMETRY"
                                    | "POINT"
                                    | "LINESTRING"
                                    | "POLYGON"
                                    | "MULTIPOINT"
                                    | "MULTILINESTRING"
                                    | "MULTIPOLYGON"
                                    | "GEOMETRYCOLLECTION"
                            )
                    }
                }
            }
        }
        _ => false,
    };
    ensure!(valid, invalid);
    Ok(upper)
}
