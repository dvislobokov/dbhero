use super::*;
use serde_json::{Value as Json, json};

fn string(bytes: Vec<u8>) -> Cell {
    match String::from_utf8(bytes) {
        Ok(value)
            if !value
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r')) =>
        {
            Cell::new(value, Kind::Text)
        }
        Ok(value) => Cell::binary(value.as_bytes()),
        Err(error) => Cell::binary(error.as_bytes()),
    }
}

pub(super) fn nested(value: Value) -> Json {
    match value {
        Value::Array(values) | Value::Set(values) => {
            Json::Array(values.into_iter().map(nested).collect())
        }
        // Keys can be binary, repeated or non-string RESP3 values.
        Value::Map(map) => Json::Array(
            map.into_iter()
                .map(|(k, v)| json!([nested(k), nested(v)]))
                .collect(),
        ),
        Value::Attribute { data, .. } => nested(*data),
        Value::Push { data, .. } => Json::Array(data.into_iter().map(nested).collect()),
        Value::Nil => Json::Null,
        Value::Int(n) => json!(n),
        Value::Double(n) if n.is_finite() => json!(n),
        Value::Boolean(b) => json!(b),
        v => Json::String(cell(v).text),
    }
}
pub(super) fn cell(value: Value) -> Cell {
    match value {
        Value::Nil => Cell::null(),
        Value::Int(n) => Cell::new(n.to_string(), Kind::Number),
        Value::Double(n) => Cell::new(
            n.to_string(),
            if n.is_finite() {
                Kind::Number
            } else {
                Kind::Text
            },
        ),
        Value::Boolean(b) => Cell::new(b.to_string(), Kind::Bool),
        Value::Okay => Cell::new("OK", Kind::Text),
        Value::BulkString(bytes) => string(bytes),
        Value::SimpleString(s) | Value::VerbatimString { text: s, .. } => Cell::new(s, Kind::Text),
        Value::ServerError(e) => Cell::new(format!("ERR · {e}"), Kind::Text),
        Value::BigNumber(n) => Cell::new(String::from_utf8_lossy(&n).into_owned(), Kind::Number),
        Value::Attribute { data, .. } => cell(*data),
        v @ (Value::Array(_) | Value::Set(_) | Value::Map(_) | Value::Push { .. }) => {
            Cell::new(nested(v).to_string(), Kind::Text)
        }
        other => Cell::new(format!("{other:?}"), Kind::Text),
    }
}
fn names(sink: &mut dyn RowSink, labels: &[&str]) -> Result<()> {
    sink.columns(labels.iter().map(|s| s.to_string()).collect())
}

pub(super) fn write(
    name: &str,
    args: &[Vec<u8>],
    value: Value,
    cancel: &Cancel,
    sink: &mut dyn RowSink,
) -> Result<()> {
    let field = tr::redis_field();
    let val = tr::redis_value();
    let key = tr::redis_key();
    match value {
        Value::Map(map) => {
            names(sink, &[key, val])?;
            for (k, v) in map {
                cancel.check()?;
                sink.row(vec![cell(k), cell(v)])?;
            }
        }
        Value::Array(mut values)
            if matches!(name, "SCAN" | "HSCAN" | "SSCAN" | "ZSCAN")
                && values.len() == 2
                && matches!(&values[1], Value::Array(_)) =>
        {
            let Value::Array(items) = values.pop().unwrap() else {
                unreachable!()
            };
            let cursor = cell(values.pop().unwrap());
            let pair = name == "ZSCAN"
                || name == "HSCAN"
                    && !args
                        .iter()
                        .skip(3)
                        .any(|s| s.eq_ignore_ascii_case(b"NOVALUES"));
            let mut labels = vec![
                tr::redis_cursor(),
                match name {
                    "SCAN" => key,
                    "HSCAN" => field,
                    _ => tr::redis_member(),
                },
            ];
            if pair {
                labels.push(if name == "ZSCAN" {
                    tr::redis_score()
                } else {
                    val
                });
            }
            names(sink, &labels)?;
            if items.is_empty() {
                let mut row = vec![cursor];
                row.resize_with(labels.len(), Cell::null);
                return sink.row(row);
            }
            let mut items = items.into_iter();
            while let Some(k) = items.next() {
                cancel.check()?;
                let mut row = vec![cursor.clone(), cell(k)];
                if pair {
                    row.push(items.next().map_or_else(Cell::null, cell));
                }
                sink.row(row)?;
            }
        }
        Value::Array(values) if matches!(name, "MGET" | "HMGET") => {
            names(sink, &[if name == "MGET" { key } else { field }, val])?;
            for (i, v) in values.into_iter().enumerate() {
                cancel.check()?;
                let label = args
                    .get(i + if name == "MGET" { 1 } else { 2 })
                    .map_or_else(Cell::null, |b| string(b.clone()));
                sink.row(vec![label, cell(v)])?;
            }
        }
        Value::Array(values)
            if name == "HGETALL"
                || (name.starts_with('Z')
                    && args
                        .iter()
                        .skip(2)
                        .any(|s| s.eq_ignore_ascii_case(b"WITHSCORES"))) =>
        {
            if name == "HGETALL" {
                names(sink, &[field, val])?;
            } else {
                names(sink, &[tr::redis_member(), tr::redis_score()])?;
            }
            let mut items = values.into_iter();
            while let Some(value) = items.next() {
                cancel.check()?;
                let mut pair = match value {
                    Value::Array(p) => p,
                    v => vec![v, items.next().unwrap_or(Value::Nil)],
                };
                if pair.len() == 2 {
                    let right = cell(pair.pop().unwrap());
                    let left = cell(pair.pop().unwrap());
                    sink.row(vec![left, right])?;
                } else {
                    sink.row(vec![cell(Value::Array(pair)), Cell::null()])?;
                }
            }
        }
        Value::Array(values) if matches!(name, "XRANGE" | "XREVRANGE") => {
            names(sink, &["ID", tr::redis_fields()])?;
            for item in values {
                cancel.check()?;
                match item {
                    Value::Array(mut pair) if pair.len() == 2 => {
                        let v = cell(pair.pop().unwrap());
                        sink.row(vec![cell(pair.pop().unwrap()), v])?;
                    }
                    v => sink.row(vec![cell(v), Cell::null()])?,
                }
            }
        }
        Value::Array(values) | Value::Set(values) => {
            names(sink, &[if name == "KEYS" { key } else { val }])?;
            for item in values {
                cancel.check()?;
                sink.row(vec![cell(item)])?;
            }
        }
        value => {
            names(sink, &[name])?;
            sink.row(vec![cell(value)])?;
        }
    }
    Ok(())
}
