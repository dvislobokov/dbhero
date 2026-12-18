use super::*;

// A projection that changes shape mid-cursor must not lose any properties.
// Use a fixed set of shortcuts and retain the complete Extended JSON document.
pub(super) fn fields(row: &Document) -> Vec<String> {
    row.keys().take(16).cloned().collect()
}
pub(super) fn header(fields: &[String]) -> Vec<String> {
    let mut names = fields.to_vec();
    let mut last = String::from("Document");
    for idx in 2.. {
        if !names.contains(&last) {
            break;
        }
        last = format!("Document ({idx})");
    }
    names.push(last);
    names
}

fn cell(value: &Bson) -> Cell {
    match value {
        Bson::Null => Cell::null(),
        Bson::String(s) => Cell::new(s.clone(), Kind::Text),
        Bson::Boolean(b) => Cell::new(b.to_string(), Kind::Bool),
        Bson::Int32(n) => Cell::new(n.to_string(), Kind::Number),
        Bson::Int64(n) => Cell::new(n.to_string(), Kind::Number),
        Bson::Double(n) if n.is_finite() => Cell::new(n.to_string(), Kind::Number),
        _ => Cell::new(value.clone().into_relaxed_extjson().to_string(), Kind::Text),
    }
}

pub(super) fn cells(fields: &[String], row: Document) -> Vec<Cell> {
    let mut cells = fields
        .iter()
        .map(|name| row.get(name).map_or_else(Cell::null, cell))
        .collect::<Vec<_>>();
    cells.push(Cell::new(
        Bson::Document(row).into_relaxed_extjson().to_string(),
        Kind::Document,
    ));
    cells
}

pub(super) fn typename(v: &Bson) -> &'static str {
    match v {
        Bson::String(_) => "string",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::Double(_) => "double",
        Bson::Decimal128(_) => "decimal",
        Bson::Null => "null",
        Bson::Boolean(_) => "bool",
        Bson::ObjectId(_) => "objectId",
        Bson::DateTime(_) => "date",
        Bson::Timestamp(_) => "timestamp",
        Bson::Binary(_) => "binData",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::RegularExpression(_) => "regex",
        Bson::MinKey => "minKey",
        Bson::MaxKey => "maxKey",
        Bson::JavaScriptCode(_) => "javascript",
        _ => "bson",
    }
}

fn field(name: &str) -> Result<String> {
    ensure!(
        !name.is_empty() && !name.starts_with('$') && !name.contains('\0'),
        tr::mongo_filter()
    );
    Ok(serde_json::to_string(name)?)
}

fn filter(f: &browse::Predicate, t: &Table) -> Result<String> {
    use browse::Operator::*;
    let id = field(&f.column)?;
    let op = match f.op {
        Equal | IsNull => "$eq",
        NotEqual | NotNull => "$ne",
        Greater => "$gt",
        Less => "$lt",
        AtLeast => "$gte",
        AtMost => "$lte",
        Contains => "$regex",
    };
    let value = if f.op.unary() {
        Bson::Null
    } else if f.op == Contains {
        let mut pattern = String::new();
        for ch in f.value.chars() {
            if "\\^$.|?*+()[]{}".contains(ch) {
                pattern.push('\\');
            }
            pattern.push(ch);
        }
        Bson::String(pattern)
    } else {
        let ty = t
            .fields
            .iter()
            .find(|c| c.name == f.column)
            .map(|c| c.ty.as_str());
        let s = f.value.trim();
        if ty == Some("string") && !s.starts_with(['"', '\'']) {
            Bson::String(f.value.clone())
        } else if ty == Some("objectId") && s.len() == 24 {
            Bson::ObjectId(bson::oid::ObjectId::parse_str(s).context(tr::mongo_filter())?)
        } else {
            match parse::scalar(s) {
                Ok(v) => v,
                Err(_) if !s.starts_with(['{', '[', '"', '\'']) => Bson::String(f.value.clone()),
                Err(e) => return Err(e),
            }
        }
    };
    Ok(format!(
        "{{{id}:{{\"{op}\":{}}}}}",
        value.into_relaxed_extjson()
    ))
}

pub(in crate::db) fn request(
    mut browse: browse::Browse,
    source: &Source,
    t: &Table,
    limit: usize,
) -> Result<Read> {
    let filters = browse
        .filters
        .iter()
        .map(|f| filter(f, t))
        .collect::<Result<Vec<_>>>()?;
    let predicate = if filters.is_empty() {
        "{}".into()
    } else {
        format!("{{\"$and\":[{}]}}", filters.join(","))
    };
    let mut sql = format!(
        "{}.find({predicate})",
        source.table_name(&t.schema, &t.name)
    );
    let mut keys = vec![];
    if let Some((name, desc)) = &browse.order {
        keys.push(format!("{}:{}", field(name)?, if *desc { -1 } else { 1 }));
    }
    // Keep headings fixed across server pages even when the first document
    // on a later page has a different shape.
    browse.document_fields = t
        .fields
        .iter()
        .take(16)
        .map(|field| field.name.clone())
        .collect();
    browse.stable = !t.view;
    if !t.view && !browse.order.as_ref().is_some_and(|(k, _)| k == "_id") {
        keys.push(format!(
            "\"_id\":{}",
            if browse.primary_desc { -1 } else { 1 }
        ));
    }
    if !keys.is_empty() {
        sql.push_str(&format!(".sort({{{}}})", keys.join(",")));
    }
    Ok(Read {
        sql,
        limit,
        browse: Some(browse),
        ..Default::default()
    })
}
