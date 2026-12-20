//! Test data generation for SQL tables. Pure: values become SQL literals for one dialect.
use crate::models::{Kind, kind};
use dbhero_core::Dialect;

/// Small deterministic generator, so a preview matches the rows that get inserted.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn range(&mut self, min: i64, max: i64) -> i64 {
        let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
        let span = (hi as i128 - lo as i128 + 1) as u128;
        (lo as i128 + (self.next() as u128 % span) as i128) as i64
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.range(0, items.len() as i64 - 1) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Leave the column out so the database default applies.
    Default,
    Null,
    Constant,
    Sequence,
    Integer,
    Decimal,
    Boolean,
    Text,
    FirstName,
    LastName,
    FullName,
    Email,
    Phone,
    City,
    Country,
    Url,
    Uuid,
    Date,
    Timestamp,
    List,
    /// Random existing value from the referenced table.
    Reference,
}

impl Rule {
    pub const ALL: [Rule; 21] = [
        Self::Default,
        Self::Null,
        Self::Constant,
        Self::Sequence,
        Self::Integer,
        Self::Decimal,
        Self::Boolean,
        Self::Text,
        Self::FirstName,
        Self::LastName,
        Self::FullName,
        Self::Email,
        Self::Phone,
        Self::City,
        Self::Country,
        Self::Url,
        Self::Uuid,
        Self::Date,
        Self::Timestamp,
        Self::List,
        Self::Reference,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Null => "null",
            Self::Constant => "constant",
            Self::Sequence => "sequence",
            Self::Integer => "integer",
            Self::Decimal => "decimal",
            Self::Boolean => "boolean",
            Self::Text => "text",
            Self::FirstName => "first_name",
            Self::LastName => "last_name",
            Self::FullName => "full_name",
            Self::Email => "email",
            Self::Phone => "phone",
            Self::City => "city",
            Self::Country => "country",
            Self::Url => "url",
            Self::Uuid => "uuid",
            Self::Date => "date",
            Self::Timestamp => "timestamp",
            Self::List => "list",
            Self::Reference => "reference",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.key() == key)
    }

    /// Hint for the parameter field, or None when the rule takes no parameter.
    pub fn parameter(self) -> Option<&'static str> {
        match self {
            Self::Constant => Some("value"),
            Self::Sequence => Some("auto | start"),
            Self::Integer | Self::Decimal => Some("min..max"),
            Self::Text => Some("max length"),
            Self::Date | Self::Timestamp => Some("2020-01-01..2025-12-31"),
            Self::List => Some("a, b, c"),
            Self::Reference => Some("schema.table.column"),
            _ => None,
        }
    }
}

/// A column to fill, with its rule and the rule's parameter text.
#[derive(Clone, Debug)]
pub struct Column {
    pub name: String,
    pub ty: String,
    pub nullable: bool,
    pub rule: Rule,
    pub parameter: String,
    /// Percent of NULLs mixed into other rules for nullable columns.
    pub nulls: u8,
}

/// Choose a rule from the column name and type.
pub fn guess(
    name: &str,
    ty: &str,
    primary: bool,
    defaulted: bool,
    reference: Option<String>,
) -> (Rule, String) {
    let n = name.to_ascii_lowercase();
    if defaulted && primary {
        return (Rule::Default, String::new());
    }
    if let Some(r) = reference {
        return (Rule::Reference, r);
    }
    let k = kind(ty);
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    match k {
        Kind::Uuid => return (Rule::Uuid, String::new()),
        Kind::Bool => return (Rule::Boolean, String::new()),
        Kind::Date => return (Rule::Date, "2020-01-01..2025-12-31".into()),
        Kind::Timestamp | Kind::TimestampTz => {
            return (Rule::Timestamp, "2020-01-01..2025-12-31".into());
        }
        Kind::I16 | Kind::I32 | Kind::I64 => {
            if primary {
                return (Rule::Sequence, "auto".into());
            }
            let max = if k == Kind::I16 { 1000 } else { 10000 };
            return (Rule::Integer, format!("0..{max}"));
        }
        Kind::F32 | Kind::F64 | Kind::Decimal => return (Rule::Decimal, "0..1000".into()),
        Kind::Json | Kind::Bytes | Kind::Time => {
            return (Rule::Default, String::new());
        }
        Kind::Text => {}
    }
    let rule = if n.ends_with("_at") || has(&["date", "time"]) {
        return (Rule::Timestamp, "2020-01-01..2025-12-31".into());
    } else if has(&["email", "mail"]) {
        Rule::Email
    } else if has(&["first_name", "firstname", "given"]) {
        Rule::FirstName
    } else if has(&["last_name", "lastname", "surname", "family"]) {
        Rule::LastName
    } else if has(&["name", "author", "user"]) {
        Rule::FullName
    } else if has(&["phone", "tel", "mobile"]) {
        Rule::Phone
    } else if has(&["city", "town"]) {
        Rule::City
    } else if has(&["country"]) {
        Rule::Country
    } else if has(&["url", "site", "link", "href"]) {
        Rule::Url
    } else if primary {
        Rule::Uuid
    } else {
        Rule::Text
    };
    let parameter = if rule == Rule::Text {
        text_limit(ty).unwrap_or(40).min(40).to_string()
    } else {
        String::new()
    };
    (rule, parameter)
}

/// Columns to fill for a described table, with guessed rules. Generated columns are left out.
pub fn plan(t: &crate::catalog::Table) -> Vec<Column> {
    t.fields
        .iter()
        .filter(|f| !f.generated)
        .map(|f| {
            let reference = t
                .links
                .iter()
                .filter(|l| !l.incoming && l.columns.len() == 1)
                .find(|l| l.columns[0].0 == f.name)
                .map(|l| {
                    if l.schema.is_empty() {
                        format!("{}.{}", l.table, l.columns[0].1)
                    } else {
                        format!("{}.{}.{}", l.schema, l.table, l.columns[0].1)
                    }
                });
            let primary = t.primary.contains(&f.name);
            let (rule, parameter) = guess(&f.name, &f.ty, primary, f.defaulted, reference);
            Column {
                name: f.name.clone(),
                ty: f.ty.clone(),
                nullable: f.nullable,
                rule,
                parameter,
                nulls: if f.nullable { 10 } else { 0 },
            }
        })
        .collect()
}

fn text_limit(ty: &str) -> Option<usize> {
    let open = ty.find('(')?;
    let close = ty[open..].find(')')? + open;
    ty[open + 1..close].trim().parse().ok()
}

const FIRST: &[&str] = &[
    "Anna", "Boris", "Clara", "David", "Elena", "Felix", "Grace", "Hugo", "Irina", "Jamal",
    "Kenji", "Lena", "Marco", "Nadia", "Oscar", "Priya", "Quinn", "Rosa", "Sven", "Tara",
];
const LAST: &[&str] = &[
    "Smith",
    "Ivanova",
    "Garcia",
    "Müller",
    "Chen",
    "Kowalski",
    "Rossi",
    "Silva",
    "Novak",
    "Tanaka",
    "Dubois",
    "Johansson",
    "O'Brien",
    "Petrov",
    "Kim",
    "Nguyen",
];
const CITIES: &[&str] = &[
    "Berlin",
    "Lisbon",
    "Kyoto",
    "Toronto",
    "Oslo",
    "Madrid",
    "Prague",
    "Seoul",
    "Lima",
    "Cape Town",
    "Melbourne",
    "Tbilisi",
    "Almaty",
    "Warsaw",
];
const COUNTRIES: &[&str] = &[
    "Germany",
    "Portugal",
    "Japan",
    "Canada",
    "Norway",
    "Spain",
    "Czechia",
    "Korea",
    "Peru",
    "South Africa",
    "Australia",
    "Georgia",
    "Kazakhstan",
    "Poland",
];
const WORDS: &[&str] = &[
    "alpha", "river", "stone", "quick", "silver", "harbor", "maple", "orbit", "pixel", "amber",
    "cedar", "delta", "ember", "frost", "lunar", "nova", "prism", "quartz", "tidal", "zephyr",
];
const DOMAINS: &[&str] = &["example.com", "example.org", "example.net", "test.dev"];

fn range_f(text: &str, default: (f64, f64)) -> (f64, f64) {
    text.split_once("..")
        .and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?)))
        .unwrap_or(default)
}

fn range_i(text: &str, default: (i64, i64)) -> (i64, i64) {
    text.split_once("..")
        .and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?)))
        .unwrap_or(default)
}

fn day_number(date: &str) -> Option<i64> {
    let d = chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    Some(
        d.signed_duration_since(chrono::NaiveDate::default())
            .num_days(),
    )
}

fn date_range(text: &str) -> (i64, i64) {
    text.split_once("..")
        .and_then(|(a, b)| Some((day_number(a)?, day_number(b)?)))
        .unwrap_or_else(|| {
            (
                day_number("2020-01-01").unwrap(),
                day_number("2025-12-31").unwrap(),
            )
        })
}

fn number(v: f64, kind: Kind) -> String {
    match kind {
        Kind::I16 | Kind::I32 | Kind::I64 => format!("{}", v.round() as i64),
        _ => format!("{v:.2}"),
    }
}

#[derive(Clone, Copy)]
struct Position<'a> {
    table: &'a str,
    row: u64,
    offset: u64,
}

/// Raw value for one row, or None for NULL. Numbers come back unquoted.
enum Value {
    Null,
    Number(String),
    Text(String),
    Raw(String),
}

// `offset` counts rows within the current statement, `row` across the whole run.
fn value(c: &Column, at: Position, rng: &mut Rng, dialect: Dialect) -> Value {
    let row = at.row;
    if c.nullable && c.nulls > 0 && rng.range(1, 100) <= c.nulls as i64 {
        return Value::Null;
    }
    let k = kind(&c.ty);
    let p = c.parameter.as_str();
    match c.rule {
        Rule::Default => Value::Raw("DEFAULT".into()),
        Rule::Null => Value::Null,
        Rule::Constant => match k {
            Kind::I16 | Kind::I32 | Kind::I64 | Kind::F32 | Kind::F64 | Kind::Decimal
                if p.trim().parse::<f64>().is_ok_and(f64::is_finite) =>
            {
                Value::Number(p.trim().into())
            }
            _ => Value::Text(p.into()),
        },
        Rule::Sequence if p.trim().parse::<i64>().is_err() => {
            // Continue after existing rows; each statement sees the ones inserted before it.
            let column = dialect.ident(&c.name, false);
            let next = at.offset + 1;
            Value::Raw(match dialect {
                Dialect::Mysql | Dialect::Maria => format!(
                    "(SELECT v + {next} FROM (SELECT COALESCE(MAX({column}), 0) AS v FROM {}) AS m)",
                    at.table
                ),
                _ => format!(
                    "(SELECT COALESCE(MAX({column}), 0) + {next} FROM {})",
                    at.table
                ),
            })
        }
        Rule::Sequence => {
            let start: i64 = p.trim().parse().unwrap_or(1);
            let v = start.saturating_add(row as i64);
            if matches!(k, Kind::Text) {
                Value::Text(v.to_string())
            } else {
                Value::Number(v.to_string())
            }
        }
        Rule::Integer => {
            let (lo, hi) = range_i(p, (0, 10000));
            Value::Number(rng.range(lo, hi).to_string())
        }
        Rule::Decimal => {
            let (lo, hi) = range_f(p, (0.0, 1000.0));
            Value::Number(number(lo + (hi - lo) * rng.unit(), k))
        }
        Rule::Boolean => {
            let on = rng.range(0, 1) == 1;
            match dialect {
                Dialect::Pg | Dialect::DuckDb | Dialect::ClickHouse => {
                    Value::Raw(if on { "TRUE" } else { "FALSE" }.into())
                }
                _ => Value::Number(if on { "1" } else { "0" }.into()),
            }
        }
        Rule::Text => {
            let max = p.trim().parse::<usize>().unwrap_or(40).max(1);
            let mut s = String::new();
            while s.len() < max {
                if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(rng.pick(WORDS));
            }
            let mut s: String = s.chars().take(max).collect();
            if let Some(first) = s.get(..1) {
                s = first.to_uppercase() + &s[1..];
            }
            Value::Text(s.trim_end().to_string())
        }
        Rule::FirstName => Value::Text(rng.pick(FIRST).into()),
        Rule::LastName => Value::Text(rng.pick(LAST).into()),
        Rule::FullName => Value::Text(format!("{} {}", rng.pick(FIRST), rng.pick(LAST))),
        Rule::Email => {
            let first = rng.pick(FIRST).to_lowercase();
            let last = rng.pick(LAST).to_lowercase().replace(['\'', 'ü'], "");
            Value::Text(format!("{first}.{last}{row}@{}", rng.pick(DOMAINS)))
        }
        Rule::Phone => Value::Text(format!(
            "+1-555-{:03}-{:04}",
            rng.range(0, 999),
            rng.range(0, 9999)
        )),
        Rule::City => Value::Text(rng.pick(CITIES).into()),
        Rule::Country => Value::Text(rng.pick(COUNTRIES).into()),
        Rule::Url => Value::Text(format!(
            "https://{}/{}/{row}",
            rng.pick(DOMAINS),
            rng.pick(WORDS)
        )),
        Rule::Uuid => {
            let mut bytes = [0u8; 16];
            bytes[..8].copy_from_slice(&rng.next().to_le_bytes());
            bytes[8..].copy_from_slice(&rng.next().to_le_bytes());
            Value::Text(
                uuid::Builder::from_random_bytes(bytes)
                    .into_uuid()
                    .to_string(),
            )
        }
        Rule::Date | Rule::Timestamp => {
            let (lo, hi) = date_range(p);
            let day =
                chrono::NaiveDate::default() + chrono::Days::new(rng.range(lo, hi).max(0) as u64);
            if c.rule == Rule::Date {
                Value::Text(day.format("%Y-%m-%d").to_string())
            } else {
                let secs = rng.range(0, 86_399);
                Value::Text(format!(
                    "{} {:02}:{:02}:{:02}",
                    day.format("%Y-%m-%d"),
                    secs / 3600,
                    secs / 60 % 60,
                    secs % 60
                ))
            }
        }
        Rule::List => {
            let items: Vec<&str> = p
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if items.is_empty() {
                return Value::Null;
            }
            let item = rng.pick(&items);
            if !matches!(k, Kind::Text) && item.parse::<f64>().is_ok_and(f64::is_finite) {
                Value::Number(item.into())
            } else {
                Value::Text(item.into())
            }
        }
        Rule::Reference => match reference_sql(dialect, p) {
            Some(sql) => Value::Raw(sql),
            None => Value::Null,
        },
    }
}

// "schema.table.column" or "table.column" → random existing value.
fn reference_sql(dialect: Dialect, target: &str) -> Option<String> {
    let parts: Vec<&str> = target.split('.').map(str::trim).collect();
    let (schema, table, column) = match parts.as_slice() {
        [t, c] => ("", *t, *c),
        [s, t, c] => (*s, *t, *c),
        _ => return None,
    };
    if table.is_empty() || column.is_empty() {
        return None;
    }
    let table = if schema.is_empty() || dialect.flat_schema() {
        dialect.ident(table, false)
    } else {
        format!(
            "{}.{}",
            dialect.ident(schema, false),
            dialect.ident(table, false)
        )
    };
    let column = dialect.ident(column, false);
    Some(match dialect {
        Dialect::Ms => format!("(SELECT TOP 1 {column} FROM {table} ORDER BY NEWID())"),
        Dialect::Mysql | Dialect::Maria => {
            // MySQL refuses a subquery on the table being inserted into; a derived table avoids it.
            format!(
                "(SELECT v FROM (SELECT {column} AS v FROM {table} ORDER BY RAND() LIMIT 1) AS r)"
            )
        }
        Dialect::ClickHouse => format!("(SELECT {column} FROM {table} ORDER BY rand() LIMIT 1)"),
        _ => format!("(SELECT {column} FROM {table} ORDER BY random() LIMIT 1)"),
    })
}

fn literal(dialect: Dialect, v: Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Number(n) | Value::Raw(n) => n,
        Value::Text(t) => dialect.text_literal(&t),
    }
}

/// Multi-row INSERT statements, `batch` rows each.
pub fn inserts(
    dialect: Dialect,
    table: &str,
    columns: &[Column],
    rows: u64,
    batch: u64,
    seed: u64,
) -> Vec<String> {
    let used: Vec<&Column> = columns.iter().filter(|c| c.rule != Rule::Default).collect();
    let mut rng = Rng::new(seed);
    let batch = batch.max(1);
    let head = if used.is_empty() {
        format!("INSERT INTO {table}")
    } else {
        let names: Vec<String> = used.iter().map(|c| dialect.ident(&c.name, false)).collect();
        format!("INSERT INTO {table} ({})", names.join(", "))
    };
    let mut out = Vec::new();
    let mut row = 0;
    while row < rows {
        let end = (row + batch).min(rows);
        if used.is_empty() {
            // Every column takes its default; one row per statement is the portable form.
            for _ in row..end {
                out.push(match dialect {
                    Dialect::Mysql | Dialect::Maria => format!("{head} () VALUES ()"),
                    _ => format!("{head} DEFAULT VALUES"),
                });
            }
        } else {
            let values: Vec<String> = (row..end)
                .map(|r| {
                    let cells: Vec<String> = used
                        .iter()
                        .map(|c| {
                            let at = Position {
                                table,
                                row: r,
                                offset: r - row,
                            };
                            literal(dialect, value(c, at, &mut rng, dialect))
                        })
                        .collect();
                    format!("({})", cells.join(", "))
                })
                .collect();
            out.push(format!("{head}\nVALUES\n  {}", values.join(",\n  ")));
        }
        row = end;
    }
    out
}

/// Whole script: statements separated by `;`, wrapped in a transaction where the dialect has one.
pub fn script(dialect: Dialect, statements: &[String]) -> String {
    let body = statements.join(";\n\n") + ";\n";
    match dialect {
        Dialect::ClickHouse => body,
        Dialect::Ms => format!("BEGIN TRANSACTION;\n\n{body}\nCOMMIT;\n"),
        Dialect::Mysql | Dialect::Maria => format!("START TRANSACTION;\n\n{body}\nCOMMIT;\n"),
        _ => format!("BEGIN;\n\n{body}\nCOMMIT;\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str, rule: Rule, parameter: &str) -> Column {
        Column {
            name: name.into(),
            ty: ty.into(),
            nullable: false,
            rule,
            parameter: parameter.into(),
            nulls: 0,
        }
    }

    #[test]
    fn guesses_follow_names_and_types() {
        assert_eq!(guess("id", "bigint", true, true, None).0, Rule::Default);
        assert_eq!(
            guess("id", "bigint", true, false, None),
            (Rule::Sequence, "auto".into())
        );
        assert_eq!(
            guess("email", "varchar(120)", false, false, None).0,
            Rule::Email
        );
        assert_eq!(
            guess("first_name", "text", false, false, None).0,
            Rule::FirstName
        );
        assert_eq!(
            guess("title", "varchar(12)", false, false, None),
            (Rule::Text, "12".into())
        );
        assert_eq!(
            guess("active", "boolean", false, false, None).0,
            Rule::Boolean
        );
        assert_eq!(
            guess("created_at", "timestamptz", false, false, None).0,
            Rule::Timestamp
        );
        assert_eq!(guess("token", "uuid", false, false, None).0, Rule::Uuid);
        assert_eq!(
            guess(
                "user_id",
                "int",
                false,
                false,
                Some("public.users.id".into())
            ),
            (Rule::Reference, "public.users.id".into())
        );
    }

    #[test]
    fn same_seed_gives_same_rows() {
        let cols = [
            col("name", "text", Rule::FullName, ""),
            col("n", "int", Rule::Integer, "5..9"),
        ];
        let a = inserts(Dialect::Pg, "t", &cols, 20, 10, 7);
        assert_eq!(a, inserts(Dialect::Pg, "t", &cols, 20, 10, 7));
        assert_ne!(a, inserts(Dialect::Pg, "t", &cols, 20, 10, 8));
        assert_eq!(a.len(), 2);
        assert!(a[0].starts_with("INSERT INTO t (name, n)\nVALUES\n  (E'"));
        assert_eq!(a[0].matches("\n  (").count(), 10);
    }

    #[test]
    fn values_respect_rules() {
        let cols = [
            col("id", "int", Rule::Sequence, "100"),
            col("n", "int", Rule::Integer, "5..9"),
            col("price", "numeric(8,2)", Rule::Decimal, "1..2"),
            col("tag", "text", Rule::List, "a, b"),
            col("c", "text", Rule::Constant, "it's"),
            col("d", "date", Rule::Date, "2024-02-01..2024-02-03"),
            col("skip", "int", Rule::Default, ""),
        ];
        let sql = inserts(Dialect::Sqlite, "t", &cols, 50, 50, 1).remove(0);
        assert!(sql.starts_with("INSERT INTO t (id, n, price, tag, c, d)\n"));
        for (i, line) in sql.lines().skip(2).enumerate() {
            let cells: Vec<&str> = line
                .trim()
                .trim_matches(['(', ')', ','])
                .split(", ")
                .collect();
            assert_eq!(cells[0], (100 + i).to_string());
            assert!((5..=9).contains(&cells[1].parse::<i64>().unwrap()));
            let price: f64 = cells[2].parse().unwrap();
            assert!((1.0..=2.0).contains(&price));
            assert!(cells[3] == "'a'" || cells[3] == "'b'");
            assert_eq!(cells[4], "'it''s'");
            assert!(["'2024-02-01'", "'2024-02-02'", "'2024-02-03'"].contains(&cells[5]));
        }
    }

    #[test]
    fn automatic_sequences_continue_from_existing_rows() {
        let cols = [col("id", "int", Rule::Sequence, "auto")];
        let pg = inserts(Dialect::Pg, "t", &cols, 3, 2, 1);
        assert_eq!(
            pg,
            [
                "INSERT INTO t (id)\nVALUES\n  ((SELECT COALESCE(MAX(id), 0) + 1 FROM t)),\n  ((SELECT COALESCE(MAX(id), 0) + 2 FROM t))",
                "INSERT INTO t (id)\nVALUES\n  ((SELECT COALESCE(MAX(id), 0) + 1 FROM t))",
            ]
        );
        let my = inserts(Dialect::Mysql, "t", &cols, 1, 1, 1).remove(0);
        assert!(my.contains("(SELECT v + 1 FROM (SELECT COALESCE(MAX(id), 0) AS v FROM t) AS m)"));
    }

    #[test]
    fn nulls_and_text_lengths() {
        let mut c = col("note", "varchar(5)", Rule::Text, "5");
        c.nullable = true;
        c.nulls = 100;
        let sql = inserts(Dialect::Pg, "t", &[c.clone()], 5, 5, 3).remove(0);
        assert_eq!(sql.matches("NULL").count(), 5);
        c.nulls = 0;
        let sql = inserts(Dialect::Ms, "t", &[c], 20, 20, 3).remove(0);
        for line in sql.lines().skip(2) {
            let text = line
                .trim()
                .trim_start_matches("(N'")
                .trim_end_matches(['\'', ')', ',']);
            assert!(text.chars().count() <= 5, "{text}");
        }
    }

    #[test]
    fn references_and_defaults_are_dialect_specific() {
        let cols = [col("user_id", "int", Rule::Reference, "app.users.id")];
        let ms = inserts(Dialect::Ms, "[o]", &cols, 1, 1, 1).remove(0);
        assert!(ms.contains("(SELECT TOP 1 id FROM app.users ORDER BY NEWID())"));
        let my = inserts(Dialect::Mysql, "o", &cols, 1, 1, 1).remove(0);
        assert!(my.contains("FROM (SELECT id AS v FROM users ORDER BY RAND() LIMIT 1) AS r)"));
        let none = [col("id", "int", Rule::Default, "")];
        assert_eq!(
            inserts(Dialect::Pg, "t", &none, 2, 10, 1),
            vec!["INSERT INTO t DEFAULT VALUES"; 2]
        );
        assert_eq!(
            inserts(Dialect::Maria, "t", &none, 1, 10, 1),
            vec!["INSERT INTO t () VALUES ()"]
        );
        let s = script(Dialect::Pg, &["INSERT 1".into(), "INSERT 2".into()]);
        assert_eq!(s, "BEGIN;\n\nINSERT 1;\n\nINSERT 2;\n\nCOMMIT;\n");
        assert!(!script(Dialect::ClickHouse, &["X".into()]).contains("BEGIN"));
    }
}
