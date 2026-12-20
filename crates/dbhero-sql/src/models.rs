//! Source-code models generated from table metadata. Pure: no UI or connection state.
use crate::catalog::{Link, Table};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    Go,
    CSharp,
    Java,
    Kotlin,
    TypeScript,
    Rust,
    Python,
    Prisma,
}

impl Lang {
    pub const ALL: [Lang; 8] = [
        Self::Go,
        Self::CSharp,
        Self::Java,
        Self::Kotlin,
        Self::TypeScript,
        Self::Rust,
        Self::Python,
        Self::Prisma,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Go => "Go",
            Self::CSharp => "C#",
            Self::Java => "Java",
            Self::Kotlin => "Kotlin",
            Self::TypeScript => "TypeScript",
            Self::Rust => "Rust",
            Self::Python => "Python",
            Self::Prisma => "Prisma",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Go => "go",
            Self::CSharp => "cs",
            Self::Java => "java",
            Self::Kotlin => "kt",
            Self::TypeScript => "ts",
            Self::Rust => "rs",
            Self::Python => "py",
            Self::Prisma => "prisma",
        }
    }
}

/// Portable category of a database column type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bool,
    I16,
    I32,
    I64,
    F32,
    F64,
    Decimal,
    Text,
    Uuid,
    Date,
    Time,
    Timestamp,
    TimestampTz,
    Bytes,
    Json,
}

// Unwrap ClickHouse wrappers, drop length/precision and array markers.
fn base_type(ty: &str) -> (String, bool) {
    let mut t = ty.trim().to_ascii_lowercase();
    let mut nullable = false;
    loop {
        let inner = [
            "nullable(",
            "lowcardinality(",
            "simpleaggregatefunction(",
            "array(",
        ]
        .iter()
        .find_map(|p| t.strip_prefix(p).and_then(|r| r.strip_suffix(')')));
        let Some(inner) = inner else { break };
        nullable |= t.starts_with("nullable(");
        t = inner.trim().to_string();
    }
    // Drop "(n)" / "(p, s)" anywhere, so "timestamp(6) with time zone" keeps its suffix.
    let mut plain = String::new();
    let mut depth = 0;
    for c in t.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let plain = plain.trim_end_matches("[]");
    let words: Vec<&str> = plain
        .split_whitespace()
        .filter(|w| !matches!(*w, "unsigned" | "signed" | "zerofill"))
        .collect();
    (words.join(" "), nullable)
}

pub fn kind(ty: &str) -> Kind {
    let (t, _) = base_type(ty);
    let t = t.as_str();
    match t {
        "bool" | "boolean" | "bit" => Kind::Bool,
        "smallint" | "int2" | "tinyint" | "int16" | "uint8" | "smallserial" => Kind::I16,
        "int" | "integer" | "int4" | "mediumint" | "serial" | "int32" | "uint16" => Kind::I32,
        "bigint" | "int8" | "bigserial" | "int64" | "uint32" | "uint64" | "hugeint" | "ubigint"
        | "uinteger" | "int128" | "int256" | "uint128" | "uint256" => Kind::I64,
        "real" | "float4" | "float32" | "smallfloat" => Kind::F32,
        "double" | "double precision" | "float" | "float8" | "float64" => Kind::F64,
        "numeric" | "decimal" | "money" | "smallmoney" | "number" => Kind::Decimal,
        "uuid" | "uniqueidentifier" => Kind::Uuid,
        "date" | "date32" => Kind::Date,
        "time" | "time without time zone" | "timetz" | "time with time zone" => Kind::Time,
        "timestamp"
        | "timestamp without time zone"
        | "datetime"
        | "datetime2"
        | "smalldatetime"
        | "datetime64" => Kind::Timestamp,
        "timestamptz" | "timestamp with time zone" | "datetimeoffset" => Kind::TimestampTz,
        "bytea" | "blob" | "binary" | "varbinary" | "image" | "longblob" | "mediumblob"
        | "tinyblob" | "bytes" => Kind::Bytes,
        "json" | "jsonb" | "object" => Kind::Json,
        _ if t.starts_with("decimal") => Kind::Decimal,
        _ if t.starts_with("timestamp") && t.contains("with time zone") => Kind::TimestampTz,
        _ => Kind::Text,
    }
}

// Postgres int8 is 64-bit while ClickHouse Int8 is 8-bit; mapping it to I64 is safe for both.

struct Column {
    name: String,
    kind: Kind,
    nullable: bool,
    primary: bool,
    array: bool,
}

fn columns(t: &Table) -> Vec<Column> {
    t.fields
        .iter()
        .map(|f| {
            let (_, wrapped) = base_type(&f.ty);
            Column {
                name: f.name.clone(),
                kind: kind(&f.ty),
                nullable: f.nullable || wrapped,
                primary: t.primary.contains(&f.name),
                array: f.ty.trim().ends_with("[]")
                    || f.ty.to_ascii_lowercase().starts_with("array("),
            }
        })
        .collect()
}

fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn capitalize(w: &str) -> String {
    let mut c = w.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn pascal(name: &str) -> String {
    let s: String = words(name).iter().map(|w| capitalize(w)).collect();
    if s.is_empty() { "Model".into() } else { s }
}

fn camel(name: &str) -> String {
    let w = words(name);
    let mut s = w.first().cloned().unwrap_or_default();
    for x in w.iter().skip(1) {
        s.push_str(&capitalize(x));
    }
    if s.is_empty() { "field".into() } else { s }
}

fn snake(name: &str) -> String {
    let s = words(name).join("_");
    if s.is_empty() { "field".into() } else { s }
}

const KEYWORDS: &[(Lang, &[&str])] = &[
    (
        Lang::Go,
        &[
            "break",
            "case",
            "chan",
            "const",
            "continue",
            "default",
            "defer",
            "else",
            "fallthrough",
            "for",
            "func",
            "go",
            "goto",
            "if",
            "import",
            "interface",
            "map",
            "package",
            "range",
            "return",
            "select",
            "struct",
            "switch",
            "type",
            "var",
        ],
    ),
    (
        Lang::CSharp,
        &[
            "abstract",
            "base",
            "bool",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "default",
            "decimal",
            "delegate",
            "do",
            "double",
            "else",
            "enum",
            "event",
            "fixed",
            "float",
            "for",
            "foreach",
            "if",
            "int",
            "interface",
            "internal",
            "is",
            "lock",
            "long",
            "namespace",
            "new",
            "null",
            "object",
            "operator",
            "out",
            "override",
            "params",
            "private",
            "protected",
            "public",
            "ref",
            "return",
            "short",
            "static",
            "string",
            "struct",
            "switch",
            "this",
            "throw",
            "try",
            "typeof",
            "using",
            "virtual",
            "void",
            "while",
        ],
    ),
    (
        Lang::Java,
        &[
            "abstract",
            "boolean",
            "break",
            "byte",
            "case",
            "catch",
            "char",
            "class",
            "const",
            "continue",
            "default",
            "do",
            "double",
            "else",
            "enum",
            "extends",
            "final",
            "float",
            "for",
            "goto",
            "if",
            "implements",
            "import",
            "int",
            "interface",
            "long",
            "native",
            "new",
            "package",
            "private",
            "protected",
            "public",
            "return",
            "short",
            "static",
            "super",
            "switch",
            "this",
            "throw",
            "throws",
            "try",
            "void",
            "volatile",
            "while",
        ],
    ),
    (
        Lang::Kotlin,
        &[
            "as",
            "break",
            "class",
            "continue",
            "do",
            "else",
            "false",
            "for",
            "fun",
            "if",
            "in",
            "interface",
            "is",
            "null",
            "object",
            "package",
            "return",
            "super",
            "this",
            "throw",
            "true",
            "try",
            "typealias",
            "val",
            "var",
            "when",
            "while",
        ],
    ),
    (Lang::TypeScript, &[]),
    (
        Lang::Rust,
        &[
            "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn",
            "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
            "return", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
            "where", "while", "async", "await", "dyn",
        ],
    ),
    (
        Lang::Python,
        &[
            "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
            "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
            "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise",
            "return", "try", "while", "with", "yield",
        ],
    ),
    (Lang::Prisma, &[]),
];

fn keyword(lang: Lang, name: &str) -> bool {
    KEYWORDS
        .iter()
        .find(|(l, _)| *l == lang)
        .is_some_and(|(_, k)| k.contains(&name))
}

// Language-safe identifier: digits cannot lead, keywords are escaped.
fn safe(lang: Lang, name: String) -> String {
    let name = if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{name}")
    } else {
        name
    };
    if !keyword(lang, &name) {
        return name;
    }
    match lang {
        Lang::CSharp => format!("@{name}"),
        Lang::Kotlin => format!("`{name}`"),
        Lang::Rust => format!("r#{name}"),
        _ => format!("{name}_"),
    }
}

fn field_name(lang: Lang, column: &str) -> String {
    let name = match lang {
        Lang::Go | Lang::CSharp => pascal(column),
        Lang::Java | Lang::Kotlin => camel(column),
        Lang::Rust | Lang::Python => snake(column),
        Lang::TypeScript | Lang::Prisma => {
            let plain = column.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && column
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_');
            if plain {
                column.to_string()
            } else if lang == Lang::TypeScript {
                return serde_json::Value::from(column).to_string();
            } else {
                camel(column)
            }
        }
    };
    safe(lang, name)
}

fn type_name(lang: Lang, t: &Table) -> String {
    safe(lang, pascal(&t.name))
}

fn quoted(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

fn scalar(lang: Lang, k: Kind) -> &'static str {
    use Kind::*;
    match lang {
        Lang::Go => match k {
            Bool => "bool",
            I16 => "int16",
            I32 => "int32",
            I64 => "int64",
            F32 => "float32",
            F64 => "float64",
            Decimal | Text | Uuid => "string",
            Date | Time | Timestamp | TimestampTz => "time.Time",
            Bytes => "[]byte",
            Json => "json.RawMessage",
        },
        Lang::CSharp => match k {
            Bool => "bool",
            I16 => "short",
            I32 => "int",
            I64 => "long",
            F32 => "float",
            F64 => "double",
            Decimal => "decimal",
            Text | Json => "string",
            Uuid => "Guid",
            Date => "DateOnly",
            Time => "TimeOnly",
            Timestamp => "DateTime",
            TimestampTz => "DateTimeOffset",
            Bytes => "byte[]",
        },
        Lang::Java => match k {
            Bool => "Boolean",
            I16 => "Short",
            I32 => "Integer",
            I64 => "Long",
            F32 => "Float",
            F64 => "Double",
            Decimal => "BigDecimal",
            Text | Json => "String",
            Uuid => "UUID",
            Date => "LocalDate",
            Time => "LocalTime",
            Timestamp => "LocalDateTime",
            TimestampTz => "OffsetDateTime",
            Bytes => "byte[]",
        },
        Lang::Kotlin => match k {
            Bool => "Boolean",
            I16 => "Short",
            I32 => "Int",
            I64 => "Long",
            F32 => "Float",
            F64 => "Double",
            Decimal => "BigDecimal",
            Text | Json => "String",
            Uuid => "UUID",
            Date => "LocalDate",
            Time => "LocalTime",
            Timestamp => "LocalDateTime",
            TimestampTz => "OffsetDateTime",
            Bytes => "ByteArray",
        },
        Lang::TypeScript => match k {
            Bool => "boolean",
            I16 | I32 | F32 | F64 => "number",
            // 64-bit integers and decimals lose precision as JS numbers.
            I64 | Decimal | Text | Uuid | Time => "string",
            Date | Timestamp | TimestampTz => "Date",
            Bytes => "Uint8Array",
            Json => "unknown",
        },
        Lang::Rust => match k {
            Bool => "bool",
            I16 => "i16",
            I32 => "i32",
            I64 => "i64",
            F32 => "f32",
            F64 => "f64",
            Decimal => "rust_decimal::Decimal",
            Text => "String",
            Uuid => "uuid::Uuid",
            Date => "chrono::NaiveDate",
            Time => "chrono::NaiveTime",
            Timestamp => "chrono::NaiveDateTime",
            TimestampTz => "chrono::DateTime<chrono::Utc>",
            Bytes => "Vec<u8>",
            Json => "serde_json::Value",
        },
        Lang::Python => match k {
            Bool => "bool",
            I16 | I32 | I64 => "int",
            F32 | F64 => "float",
            Decimal => "Decimal",
            Text => "str",
            Uuid => "UUID",
            Date => "date",
            Time => "time",
            Timestamp | TimestampTz => "datetime",
            Bytes => "bytes",
            Json => "Any",
        },
        Lang::Prisma => match k {
            Bool => "Boolean",
            I16 | I32 => "Int",
            I64 => "BigInt",
            F32 | F64 => "Float",
            Decimal => "Decimal",
            Text | Uuid | Time => "String",
            Date | Timestamp | TimestampTz => "DateTime",
            Bytes => "Bytes",
            Json => "Json",
        },
    }
}

fn uses(tables: &[Table], f: impl Fn(&Column) -> bool) -> bool {
    tables.iter().flat_map(columns).any(|c| f(&c))
}

pub fn render(lang: Lang, tables: &[Table]) -> String {
    let mut out = String::new();
    header(lang, tables, &mut out);
    for (i, t) in tables.iter().enumerate() {
        if i > 0 || !out.is_empty() {
            out.push('\n');
        }
        match lang {
            Lang::Go => go(t, &mut out),
            Lang::CSharp => csharp(t, &mut out),
            Lang::Java => java(t, &mut out),
            Lang::Kotlin => kotlin(t, &mut out),
            Lang::TypeScript => typescript(t, &mut out),
            Lang::Rust => rust(t, &mut out),
            Lang::Python => python(t, &mut out),
            Lang::Prisma => prisma(t, tables, &mut out),
        }
    }
    out
}

fn header(lang: Lang, tables: &[Table], out: &mut String) {
    let time = uses(tables, |c| {
        matches!(
            c.kind,
            Kind::Date | Kind::Time | Kind::Timestamp | Kind::TimestampTz
        )
    });
    match lang {
        Lang::Go => {
            out.push_str("package models\n");
            let json = uses(tables, |c| c.kind == Kind::Json);
            match (time, json) {
                (true, true) => out.push_str("\nimport (\n\t\"encoding/json\"\n\t\"time\"\n)\n"),
                (true, false) => out.push_str("\nimport \"time\"\n"),
                (false, true) => out.push_str("\nimport \"encoding/json\"\n"),
                _ => {}
            }
        }
        Lang::CSharp => out.push_str(
            "using System;\nusing System.ComponentModel.DataAnnotations;\nusing System.ComponentModel.DataAnnotations.Schema;\n",
        ),
        Lang::Java => {
            out.push_str("import jakarta.persistence.*;\n");
            if uses(tables, |c| c.kind == Kind::Decimal) {
                out.push_str("import java.math.BigDecimal;\n");
            }
            if time {
                out.push_str("import java.time.*;\n");
            }
            if uses(tables, |c| c.kind == Kind::Uuid) {
                out.push_str("import java.util.UUID;\n");
            }
        }
        Lang::Kotlin => {
            if uses(tables, |c| c.kind == Kind::Decimal) {
                out.push_str("import java.math.BigDecimal\n");
            }
            if time {
                out.push_str("import java.time.*\n");
            }
            if uses(tables, |c| c.kind == Kind::Uuid) {
                out.push_str("import java.util.UUID\n");
            }
        }
        Lang::Python => {
            out.push_str("from dataclasses import dataclass\n");
            let mut typing = vec!["Optional"];
            if uses(tables, |c| c.kind == Kind::Json) {
                typing.insert(0, "Any");
            }
            if uses(tables, |c| c.array) {
                typing.push("List");
            }
            let _ = writeln!(out, "from typing import {}", typing.join(", "));
            let dt: Vec<&str> = [
                (Kind::Date, "date"),
                (Kind::Time, "time"),
                (Kind::Timestamp, "datetime"),
            ]
            .into_iter()
            .filter(|(k, _)| {
                uses(tables, |c| {
                    c.kind == *k || (*k == Kind::Timestamp && c.kind == Kind::TimestampTz)
                })
            })
            .map(|(_, n)| n)
            .collect();
            if !dt.is_empty() {
                let _ = writeln!(out, "from datetime import {}", dt.join(", "));
            }
            if uses(tables, |c| c.kind == Kind::Decimal) {
                out.push_str("from decimal import Decimal\n");
            }
            if uses(tables, |c| c.kind == Kind::Uuid) {
                out.push_str("from uuid import UUID\n");
            }
        }
        Lang::TypeScript | Lang::Rust | Lang::Prisma => {}
    }
}

fn doc(out: &mut String, indent: &str, open: &str, line: &str, close: &str, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    if !open.is_empty() {
        let _ = writeln!(out, "{indent}{open}");
    }
    for l in text.lines() {
        let _ = writeln!(out, "{indent}{line}{l}");
    }
    if !close.is_empty() {
        let _ = writeln!(out, "{indent}{close}");
    }
}

fn go(t: &Table, out: &mut String) {
    doc(out, "", "", "// ", "", &t.comment);
    let _ = writeln!(out, "type {} struct {{", type_name(Lang::Go, t));
    for c in columns(t) {
        let mut ty = scalar(Lang::Go, c.kind).to_string();
        if c.array {
            ty = format!("[]{ty}");
        } else if c.nullable && c.kind != Kind::Bytes && c.kind != Kind::Json {
            ty = format!("*{ty}");
        }
        let tag = c.name.replace('"', "\\\"");
        let _ = writeln!(
            out,
            "\t{} {ty} `db:\"{tag}\" json:\"{tag}\"`",
            field_name(Lang::Go, &c.name)
        );
    }
    out.push_str("}\n");
}

fn csharp(t: &Table, out: &mut String) {
    doc(
        out,
        "",
        "/// <summary>",
        "/// ",
        "/// </summary>",
        &t.comment,
    );
    let table = if t.schema.is_empty() {
        format!("[Table({})]", quoted(&t.name))
    } else {
        format!(
            "[Table({}, Schema = {})]",
            quoted(&t.name),
            quoted(&t.schema)
        )
    };
    let _ = writeln!(
        out,
        "{table}\npublic class {}\n{{",
        type_name(Lang::CSharp, t)
    );
    for c in columns(t) {
        if c.primary {
            out.push_str("    [Key]\n");
        }
        let mut ty = scalar(Lang::CSharp, c.kind).to_string();
        if c.array {
            ty.push_str("[]");
        }
        let reference = c.array || matches!(c.kind, Kind::Text | Kind::Json | Kind::Bytes);
        if c.nullable {
            ty.push('?');
        }
        let init = if reference && !c.nullable {
            " = default!;"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    [Column({})]\n    public {ty} {} {{ get; set; }}{init}",
            quoted(&c.name),
            field_name(Lang::CSharp, &c.name)
        );
    }
    out.push_str("}\n");
}

fn java(t: &Table, out: &mut String) {
    doc(out, "", "/**", " * ", " */", &t.comment);
    let schema = if t.schema.is_empty() {
        String::new()
    } else {
        format!(", schema = {}", quoted(&t.schema))
    };
    let _ = writeln!(
        out,
        "@Entity\n@Table(name = {}{schema})\npublic class {} {{",
        quoted(&t.name),
        type_name(Lang::Java, t)
    );
    for c in columns(t) {
        if c.primary {
            out.push_str("    @Id\n");
        }
        let mut ty = scalar(Lang::Java, c.kind).to_string();
        if c.array {
            ty.push_str("[]");
        }
        let nullable = if c.nullable { "" } else { ", nullable = false" };
        let _ = writeln!(
            out,
            "    @Column(name = {}{nullable})\n    private {ty} {};",
            quoted(&c.name),
            field_name(Lang::Java, &c.name)
        );
    }
    out.push_str("}\n");
}

fn kotlin(t: &Table, out: &mut String) {
    doc(out, "", "/**", " * ", " */", &t.comment);
    let _ = writeln!(out, "data class {}(", type_name(Lang::Kotlin, t));
    for c in columns(t) {
        let mut ty = scalar(Lang::Kotlin, c.kind).to_string();
        if c.array {
            ty = format!("List<{ty}>");
        }
        let tail = if c.nullable { "? = null" } else { "" };
        let _ = writeln!(
            out,
            "    // column: {}\n    val {}: {ty}{tail},",
            c.name,
            field_name(Lang::Kotlin, &c.name)
        );
    }
    out.push_str(")\n");
}

fn typescript(t: &Table, out: &mut String) {
    doc(out, "", "/**", " * ", " */", &t.comment);
    let _ = writeln!(
        out,
        "export interface {} {{",
        type_name(Lang::TypeScript, t)
    );
    for c in columns(t) {
        let mut ty = scalar(Lang::TypeScript, c.kind).to_string();
        if c.array {
            ty.push_str("[]");
        }
        if c.nullable {
            ty.push_str(" | null");
        }
        let _ = writeln!(out, "  {}: {ty};", field_name(Lang::TypeScript, &c.name));
    }
    out.push_str("}\n");
}

fn rust(t: &Table, out: &mut String) {
    doc(out, "", "", "/// ", "", &t.comment);
    let _ = writeln!(
        out,
        "#[derive(Debug, Clone)]\npub struct {} {{",
        type_name(Lang::Rust, t)
    );
    for c in columns(t) {
        let mut ty = scalar(Lang::Rust, c.kind).to_string();
        if c.array {
            ty = format!("Vec<{ty}>");
        }
        if c.nullable {
            ty = format!("Option<{ty}>");
        }
        let name = field_name(Lang::Rust, &c.name);
        if name != c.name {
            let _ = writeln!(out, "    /// Column `{}`.", c.name);
        }
        let _ = writeln!(out, "    pub {name}: {ty},");
    }
    out.push_str("}\n");
}

fn python(t: &Table, out: &mut String) {
    let _ = writeln!(out, "@dataclass\nclass {}:", type_name(Lang::Python, t));
    doc(
        out,
        "    ",
        "\"\"\"",
        "",
        "\"\"\"",
        &t.comment.replace("\"\"\"", "'''"),
    );
    let cols = columns(t);
    if cols.is_empty() {
        out.push_str("    pass\n");
    }
    // Fields with defaults must follow the required ones.
    let (required, optional): (Vec<_>, Vec<_>) = cols.into_iter().partition(|c| !c.nullable);
    for c in required.iter().chain(&optional) {
        let mut ty = scalar(Lang::Python, c.kind).to_string();
        if c.array {
            ty = format!("List[{ty}]");
        }
        let name = field_name(Lang::Python, &c.name);
        let note = if name != c.name {
            format!("  # column: {}", c.name)
        } else {
            String::new()
        };
        if c.nullable {
            let _ = writeln!(out, "    {name}: Optional[{ty}] = None{note}");
        } else {
            let _ = writeln!(out, "    {name}: {ty}{note}");
        }
    }
}

fn related<'a>(tables: &'a [Table], link: &Link) -> Option<&'a Table> {
    tables
        .iter()
        .find(|t| t.name == link.table && (link.schema.is_empty() || t.schema == link.schema))
}

// Native @db attributes are provider-specific, so models keep Prisma's portable scalar types.
fn prisma(t: &Table, tables: &[Table], out: &mut String) {
    doc(out, "", "", "/// ", "", &t.comment);
    let model = type_name(Lang::Prisma, t);
    let _ = writeln!(out, "model {model} {{");
    let cols = columns(t);
    let single_key = t.primary.len() == 1;
    let mut names = Vec::new();
    for c in &cols {
        let name = field_name(Lang::Prisma, &c.name);
        let mut ty = scalar(Lang::Prisma, c.kind).to_string();
        if c.array {
            ty.push_str("[]");
        } else if c.nullable {
            ty.push('?');
        }
        let mut attrs = String::new();
        if c.primary && single_key {
            attrs.push_str(" @id");
        }
        if name != c.name {
            let _ = write!(attrs, " @map({})", quoted(&c.name));
        }
        let _ = writeln!(out, "  {name} {ty}{attrs}");
        names.push((c.name.clone(), name));
    }
    let field = |col: &str| {
        names
            .iter()
            .find(|(c, _)| c == col)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| field_name(Lang::Prisma, col))
    };
    for link in t.links.iter().filter(|l| !l.incoming) {
        let Some(target) = related(tables, link) else {
            continue;
        };
        let fields: Vec<String> = link.columns.iter().map(|(l, _)| field(l)).collect();
        let refs: Vec<String> = link
            .columns
            .iter()
            .map(|(_, r)| field_name(Lang::Prisma, r))
            .collect();
        let optional = link
            .columns
            .iter()
            .any(|(l, _)| cols.iter().any(|c| &c.name == l && c.nullable));
        let relation = camel(&target.name);
        let relation = if names.iter().any(|(_, n)| *n == relation) {
            format!("{relation}Ref")
        } else {
            relation
        };
        let _ = writeln!(
            out,
            "  {relation} {}{} @relation({}fields: [{}], references: [{}])",
            type_name(Lang::Prisma, target),
            if optional { "?" } else { "" },
            if link.name.is_empty() {
                String::new()
            } else {
                format!("{}, ", quoted(&link.name))
            },
            fields.join(", "),
            refs.join(", "),
        );
    }
    // Prisma requires the opposite side of every relation.
    for other in tables {
        for link in other.links.iter().filter(|l| !l.incoming) {
            if related(tables, link).is_none_or(|r| !std::ptr::eq(r, t)) {
                continue;
            }
            let name = format!("{}List", camel(&other.name));
            let label = if link.name.is_empty() {
                String::new()
            } else {
                format!(" @relation({})", quoted(&link.name))
            };
            let _ = writeln!(out, "  {name} {}[]{label}", type_name(Lang::Prisma, other));
        }
    }
    if t.primary.len() > 1 {
        let keys: Vec<String> = t.primary.iter().map(|k| field(k)).collect();
        let _ = writeln!(out, "\n  @@id([{}])", keys.join(", "));
    }
    let _ = writeln!(out, "  @@map({})", quoted(&t.name));
    // @@schema needs the multiSchema setup, so it is only written when schemas differ.
    let multi = tables.iter().any(|o| o.schema != t.schema);
    if multi && !t.schema.is_empty() {
        let _ = writeln!(out, "  @@schema({})", quoted(&t.schema));
    }
    out.push_str("}\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Field;

    fn field(name: &str, ty: &str, nullable: bool) -> Field {
        Field {
            name: name.into(),
            ty: ty.into(),
            editor: Default::default(),
            nullable,
            generated: false,
            defaulted: false,
        }
    }

    fn sample() -> Vec<Table> {
        let users = Table {
            schema: "public".into(),
            name: "users".into(),
            primary: vec!["id".into()],
            fields: vec![field("id", "bigint", false)],
            ..Default::default()
        };
        let orders = Table {
            schema: "public".into(),
            name: "order_items".into(),
            comment: "Line items".into(),
            primary: vec!["id".into()],
            fields: vec![
                field("id", "bigint", false),
                field("name", "varchar(80)", false),
                field("email", "text", true),
                field("created_at", "timestamp with time zone", false),
                field("price", "numeric(10,2)", false),
                field("user_id", "bigint", true),
                field("type", "text", false),
            ],
            links: vec![Link {
                name: "order_items_user_fk".into(),
                schema: "public".into(),
                table: "users".into(),
                columns: vec![("user_id".into(), "id".into())],
                incoming: false,
            }],
            ..Default::default()
        };
        vec![orders, users]
    }

    #[test]
    fn types_map_across_dialects() {
        for (ty, k) in [
            ("bigint", Kind::I64),
            ("int8", Kind::I64),
            ("Int8", Kind::I64),
            ("integer", Kind::I32),
            ("smallint", Kind::I16),
            ("tinyint(1)", Kind::I16),
            ("Nullable(UInt64)", Kind::I64),
            ("LowCardinality(String)", Kind::Text),
            ("varchar(255)", Kind::Text),
            ("nvarchar(max)", Kind::Text),
            ("numeric(10,2)", Kind::Decimal),
            ("Decimal(18, 4)", Kind::Decimal),
            ("double precision", Kind::F64),
            ("Float32", Kind::F32),
            ("uuid", Kind::Uuid),
            ("uniqueidentifier", Kind::Uuid),
            ("timestamp with time zone", Kind::TimestampTz),
            ("timestamptz", Kind::TimestampTz),
            ("datetime2(7)", Kind::Timestamp),
            ("DateTime64(3)", Kind::Timestamp),
            ("date", Kind::Date),
            ("bytea", Kind::Bytes),
            ("varbinary(16)", Kind::Bytes),
            ("jsonb", Kind::Json),
            ("boolean", Kind::Bool),
            ("bit", Kind::Bool),
            ("integer[]", Kind::I32),
            ("HUGEINT", Kind::I64),
            ("timestamp(6) with time zone", Kind::TimestampTz),
            ("bigint unsigned", Kind::I64),
            ("Array(Int32)", Kind::I32),
        ] {
            assert_eq!(kind(ty), k, "{ty}");
        }
        assert!(base_type("Nullable(String)").1);
    }

    #[test]
    fn go_structs_tag_original_columns() {
        let s = render(Lang::Go, &sample());
        assert!(s.starts_with("package models\n\nimport \"time\"\n"));
        assert!(s.contains("// Line items\ntype OrderItems struct {"));
        assert!(s.contains("\tId int64 `db:\"id\" json:\"id\"`"));
        assert!(s.contains("\tEmail *string `db:\"email\" json:\"email\"`"));
        assert!(s.contains("\tCreatedAt time.Time `db:\"created_at\""));
        assert!(s.contains("\tType string `db:\"type\""));
    }

    #[test]
    fn csharp_and_java_annotate_tables() {
        let s = render(Lang::CSharp, &sample());
        assert!(
            s.contains("[Table(\"order_items\", Schema = \"public\")]\npublic class OrderItems")
        );
        assert!(s.contains("    [Key]\n    [Column(\"id\")]\n    public long Id { get; set; }"));
        assert!(s.contains("public string? Email { get; set; }"));
        assert!(s.contains("public string Name { get; set; } = default!;"));
        assert!(s.contains("public DateTimeOffset CreatedAt"));
        let s = render(Lang::Java, &sample());
        assert!(s.contains("import java.math.BigDecimal;"));
        assert!(s.contains("@Entity\n@Table(name = \"order_items\", schema = \"public\")\npublic class OrderItems {"));
        assert!(s.contains(
            "    @Id\n    @Column(name = \"id\", nullable = false)\n    private Long id;"
        ));
        assert!(s.contains("@Column(name = \"created_at\", nullable = false)\n    private OffsetDateTime createdAt;"));
    }

    #[test]
    fn kotlin_typescript_rust_python_mark_nullability() {
        let s = render(Lang::Kotlin, &sample());
        assert!(s.contains("data class OrderItems("));
        assert!(s.contains("val email: String? = null,"));
        let s = render(Lang::TypeScript, &sample());
        assert!(s.contains("export interface OrderItems {"));
        assert!(s.contains("  email: string | null;"));
        assert!(s.contains("  id: string;"));
        let s = render(Lang::Rust, &sample());
        assert!(s.contains("pub email: Option<String>,"));
        assert!(s.contains("pub r#type: String,"));
        assert!(s.contains("pub price: rust_decimal::Decimal,"));
        let s = render(Lang::Python, &sample());
        assert!(s.contains("from datetime import datetime"));
        assert!(s.contains("from decimal import Decimal"));
        assert!(s.contains("    type: str\n"));
        let email = s.find("email: Optional[str] = None").unwrap();
        assert!(email > s.find("    price: Decimal").unwrap());
    }

    #[test]
    fn prisma_models_include_relations_and_maps() {
        let s = render(Lang::Prisma, &sample());
        assert!(s.contains("model OrderItems {"));
        assert!(s.contains("  id BigInt @id\n"));
        assert!(s.contains("  created_at DateTime\n"));
        assert!(s.contains(
            "  users Users? @relation(\"order_items_user_fk\", fields: [user_id], references: [id])"
        ));
        assert!(s.contains("  @@map(\"order_items\")\n}"));
        assert!(!s.contains("@@schema"));
        assert!(s.contains("model Users {"));
        assert!(s.contains("  orderItemsList OrderItems[] @relation(\"order_items_user_fk\")"));
    }

    #[test]
    fn unsafe_names_are_escaped_but_keep_the_column() {
        let t = Table {
            name: "2fa codes".into(),
            fields: vec![
                field("class", "text", false),
                field("1st", "int", false),
                field("user name", "text", false),
            ],
            ..Default::default()
        };
        let t = std::slice::from_ref(&t);
        assert!(render(Lang::Go, t).contains("type _2faCodes struct"));
        let cs = render(Lang::CSharp, t);
        assert!(cs.contains("[Column(\"1st\")]\n    public int _1st"));
        assert!(render(Lang::Kotlin, t).contains("val `class`: String,"));
        assert!(render(Lang::Python, t).contains("    class_: str  # column: class"));
        assert!(render(Lang::TypeScript, t).contains("  \"user name\": string;"));
        assert!(render(Lang::Prisma, t).contains("  userName String @map(\"user name\")"));
        assert!(render(Lang::Java, t).contains("private String class_;"));
    }
}
