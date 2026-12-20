use super::*;
use serde_json::Value;

pub(super) fn cell(value: Option<CqlValue>) -> Cell {
    use CqlValue::*;
    let Some(value) = value else {
        return Cell::null();
    };
    match value {
        Ascii(s) | Text(s) => Cell::new(s, Kind::Text),
        Empty => Cell::new("", Kind::Text),
        Blob(data) => Cell::binary(&data),
        Boolean(b) => Cell::new(b.to_string(), Kind::Bool),
        Decimal(n) => Cell::new(bigdecimal::BigDecimal::from(n).to_string(), Kind::Number),
        Varint(n) => Cell::new(num_bigint::BigInt::from(n).to_string(), Kind::Number),
        Double(n) if !n.is_finite() => Cell::new(n.to_string(), Kind::Text),
        Float(n) if !n.is_finite() => Cell::new(n.to_string(), Kind::Text),
        Counter(_) | Int(_) | BigInt(_) | SmallInt(_) | TinyInt(_) | Double(_) | Float(_) => {
            Cell::new(value.to_string(), Kind::Number)
        }
        Date(d) => Cell::new(
            d.try_into()
                .map(|d: chrono::NaiveDate| d.to_string())
                .unwrap_or_else(|_| d.0.to_string()),
            Kind::Text,
        ),
        Timestamp(t) => Cell::new(
            chrono::DateTime::from_timestamp_millis(t.0)
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
                .unwrap_or_else(|| t.0.to_string()),
            Kind::Text,
        ),
        Time(_) | Inet(_) => Cell::new(value.to_string().trim_matches('\''), Kind::Text),
        List(_) | Set(_) | Vector(_) | Tuple(_) | Map(_) | UserDefinedType { .. } => {
            Cell::new(json(Some(value)).to_string(), Kind::Text)
        }
        _ => Cell::new(value.to_string(), Kind::Text),
    }
}

// Keep non-string map keys lossless. A JSON object could silently flatten
// distinct typed keys, so use ordered pairs for such maps.
fn json(value: Option<CqlValue>) -> Value {
    use CqlValue::*;
    match value {
        None => Value::Null,
        Some(List(items) | Set(items) | Vector(items)) => {
            Value::Array(items.into_iter().map(|v| json(Some(v))).collect())
        }
        Some(Tuple(items)) => Value::Array(items.into_iter().map(json).collect()),
        Some(UserDefinedType { fields, .. }) => {
            Value::Object(fields.into_iter().map(|(k, v)| (k, json(v))).collect())
        }
        Some(Map(items)) if items.iter().all(|(k, _)| matches!(k, Ascii(_) | Text(_))) => {
            Value::Object(
                items
                    .into_iter()
                    .map(|(k, v)| (cell(Some(k)).text, json(Some(v))))
                    .collect(),
            )
        }
        Some(Map(items)) => Value::Array(
            items
                .into_iter()
                .map(|(k, v)| Value::Array(vec![json(Some(k)), json(Some(v))]))
                .collect(),
        ),
        Some(Boolean(b)) => Value::Bool(b),
        other => {
            let c = cell(other);
            if c.kind == Kind::Number
                && let Ok(n) = c.text.parse::<serde_json::Number>()
            {
                return Value::Number(n);
            }
            Value::String(c.text)
        }
    }
}
