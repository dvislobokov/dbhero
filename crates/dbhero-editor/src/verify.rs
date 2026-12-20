//! Editor checks shared with the application's live PostgreSQL tests.
use super::*;

pub(crate) fn scope(
    mut schemas: Vec<String>,
    path: Vec<String>,
    siblings: Vec<String>,
    pg: bool,
) -> IndexScope {
    if pg && !schemas.iter().any(|name| name == "pg_catalog") {
        schemas.push("pg_catalog".into());
    }
    IndexScope::new(path, schemas, siblings)
}
pub(crate) fn index(source: Source) -> Arc<Index> {
    let db::Catalog {
        schemas,
        tables,
        namespace,
        siblings,
        ..
    } = source.catalog().unwrap();
    let scope = scope(schemas, namespace.path, siblings, source.pg());
    Index::new(&source, &tables, &scope)
}
pub(crate) fn items(index: &Index, d: Dialect, sql: &str) -> Vec<Choice> {
    let offset = sql.find('|').unwrap_or(sql.len());
    let sql = sql.replace('|', "");
    Query::parse(&sql, offset, d, false)
        .map(|q| index.suggest(&q, d))
        .unwrap_or_default()
}
pub(crate) fn names(index: &Index, d: Dialect, sql: &str) -> Vec<String> {
    items(index, d, sql).into_iter().map(|c| c.name).collect()
}
pub(crate) fn check_sizes(i: &Index) {
    for sql in [
        "SELECT pg_tablesize",
        "select PG_TABLESIZ",
        "pg_tablesize",
        "SELECT pgtablesize",
        "SELECT pg_catalog.pg_tablesize",
        "SELECT pg_size_pretty(pg_tablesiz",
        "SELECT * FROM pg_tablesize",
        "SELECT * FROM customers WHERE pg_tablesize",
    ] {
        let results = items(i, Pg, sql);
        assert_eq!(
            results.first().map(|c| c.insert.as_str()),
            Some("pg_table_size("),
            "{sql}"
        );
    }
    assert_eq!(
        items(i, Pg, "SELECT pg_tablesize|('customers')")[0].insert,
        "pg_table_size"
    );
    assert_eq!(
        items(i, Pg, "SELECT pg_totalrelationsize")[0].insert,
        "pg_total_relation_size("
    );
    assert!(
        names(i, Pg, "SELECT pg_")
            .iter()
            .take(15)
            .any(|s| s == "pg_table_size")
    );
}

pub(crate) fn verify_pg(i: &Index) {
    check_sizes(i);
    let call = items(i, Pg, "SELECT pg_tablesize").remove(0);
    assert!(
        call.docs
            .iter()
            .any(|s| s.contains("regclass") && s.contains("bigint"))
    );
    assert_eq!(
        i.source
            .query(&format!(
                "SELECT {}'public.customers'::regclass)",
                call.insert
            ))
            .unwrap()
            .rows
            .len(),
        1
    );
    assert_eq!(
        items(i, Pg, "SELECT pg_getfunctionidentityargu")[0].insert,
        "pg_get_function_identity_arguments("
    );
    assert_eq!(
        items(i, Pg, "SELECT * FROM cust")[0].insert,
        "public.customers"
    );
    assert_eq!(
        items(i, Pg, "SELECT * FROM public.cust")[0].insert,
        "customers"
    );
    assert!(names(i, Pg, "SELECT c.i| FROM public.customers c").contains(&"id".into()));
    assert!(names(i, Pg, "SELECT pg_catalog.pg_typeo").contains(&"pg_typeof".into()));
    assert!(names(i, Pg, "SELECT 'a'::pg_catalog.var").contains(&"varchar".into()));
    assert!(
        i.cache
            .lock()
            .unwrap()
            .symbols
            .as_ref()
            .unwrap()
            .items
            .len()
            > 1000
    );
}

pub fn verify_scopes(source: Source) {
    let i = index(source);
    let in_scope = |sql: &str, scope: &str| {
        let offset = sql.find('|').unwrap_or(sql.len());
        let q = Query::parse(&sql.replace('|', ""), offset, Pg, false).unwrap();
        i.suggest_in(&q, Pg, Some(scope))
    };
    for scope in ["public", "archive", "public"] {
        let c = in_scope("SELECT o.| FROM orders o", scope);
        assert_eq!(c.iter().any(|c| c.name == "note"), scope == "archive");
        assert_eq!(c.iter().any(|c| c.name == "amount"), scope == "public");
        let call = "SELECT qa_inc(";
        let q = Query::parse(call, call.len(), Pg, false).unwrap();
        let hint = i.signature(&q, Some(scope));
        assert_eq!(hint.is_some(), scope == "archive");
        if let Some(hint) = hint {
            assert!(hint.label().contains("integer"));
        }
        let overloaded = "SELECT pg_catalog.date_trunc('week', ";
        let q = Query::parse(overloaded, overloaded.len(), Pg, false).unwrap();
        let mut hint = i.signature(&q, Some(scope)).unwrap();
        assert!(hint.count() >= 2);
        let current = hint.label().to_owned();
        hint.cycle();
        assert_ne!(hint.label(), current);
        let routine = in_scope("SELECT qa_inc", scope);
        assert_eq!(
            routine[0].insert,
            if scope == "public" {
                "archive.qa_inc("
            } else {
                "qa_inc("
            }
        );
        let t = in_scope("SELECT * FROM ord", scope);
        assert_eq!(t[0].insert, format!("{scope}.orders"));
    }
}

pub fn verify_pg_source(source: Source) {
    verify_pg(&index(source));
}
