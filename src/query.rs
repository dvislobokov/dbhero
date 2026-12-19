// SELECT generation for the visual query builder. Pure: no UI or connection state.
use crate::editor::Dialect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JoinKind {
    #[default]
    Inner,
    Left,
    Right,
    Full,
}

impl JoinKind {
    pub const ALL: [JoinKind; 4] = [Self::Inner, Self::Left, Self::Right, Self::Full];

    pub fn label(self) -> &'static str {
        match self {
            Self::Inner => "INNER JOIN",
            Self::Left => "LEFT JOIN",
            Self::Right => "RIGHT JOIN",
            Self::Full => "FULL JOIN",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Op {
    #[default]
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Like,
    NotLike,
    In,
    IsNull,
    IsNotNull,
    Between,
}

impl Op {
    pub const ALL: [Op; 12] = [
        Self::Eq,
        Self::Ne,
        Self::Gt,
        Self::Ge,
        Self::Lt,
        Self::Le,
        Self::Like,
        Self::NotLike,
        Self::In,
        Self::IsNull,
        Self::IsNotNull,
        Self::Between,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "<>",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Like => "LIKE",
            Self::NotLike => "NOT LIKE",
            Self::In => "IN",
            Self::IsNull => "IS NULL",
            Self::IsNotNull => "IS NOT NULL",
            Self::Between => "BETWEEN",
        }
    }

    // Operators without a right-hand value.
    pub fn unary(self) -> bool {
        matches!(self, Self::IsNull | Self::IsNotNull)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableRef {
    pub schema: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Join {
    pub kind: JoinKind,
    pub table: TableRef,
    // Column of an earlier table: bare means the base table, "tN.col" names an alias.
    pub left: String,
    // Column of the joined table.
    pub right: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub column: String,
    pub op: Op,
    pub value: String,
    pub value2: String,
    // Combine with the previous condition using OR instead of AND.
    pub or: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub desc: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub table: Option<TableRef>,
    pub columns: Vec<String>,
    pub joins: Vec<Join>,
    pub filters: Vec<Filter>,
    pub order: Vec<Sort>,
    pub distinct: bool,
    pub limit: Option<u64>,
}

impl Query {
    pub fn build(&self, dialect: Dialect) -> String {
        let Some(table) = &self.table else {
            return String::new();
        };
        let aliased = !self.joins.is_empty();
        let column = |name: &str| column(dialect, name, aliased);
        let mut sql = String::from("SELECT ");
        if self.distinct {
            sql.push_str("DISTINCT ");
        }
        if let (Dialect::Ms, Some(n)) = (dialect, self.limit) {
            sql.push_str(&format!("TOP {n} "));
        }
        let columns: Vec<_> = self
            .columns
            .iter()
            .filter(|c| !c.is_empty())
            .map(|c| column(c))
            .collect();
        if columns.is_empty() {
            sql.push('*');
        } else {
            sql.push_str(&columns.join(", "));
        }
        sql.push_str("\nFROM ");
        sql.push_str(&table_name(dialect, table));
        if aliased {
            sql.push_str(" AS t0");
        }
        for (i, join) in self.joins.iter().enumerate() {
            let alias = format!("t{}", i + 1);
            sql.push_str(&format!(
                "\n{} {} AS {alias} ON {} = {alias}.{}",
                join.kind.label(),
                table_name(dialect, &join.table),
                column(&join.left),
                dialect.ident(&join.right, false),
            ));
        }
        let mut first = true;
        for filter in self.filters.iter().filter(|f| !f.column.is_empty()) {
            if first {
                sql.push_str("\nWHERE ");
                first = false;
            } else {
                sql.push_str(if filter.or { "\n   OR " } else { "\n  AND " });
            }
            sql.push_str(&condition(dialect, &column(&filter.column), filter));
        }
        let order: Vec<_> = self
            .order
            .iter()
            .filter(|s| !s.column.is_empty())
            .map(|s| {
                let c = column(&s.column);
                if s.desc { format!("{c} DESC") } else { c }
            })
            .collect();
        if !order.is_empty() {
            sql.push_str("\nORDER BY ");
            sql.push_str(&order.join(", "));
        }
        if let Some(n) = self.limit
            && dialect != Dialect::Ms
        {
            sql.push_str(&format!("\nLIMIT {n}"));
        }
        sql
    }
}

fn table_name(dialect: Dialect, table: &TableRef) -> String {
    let name = dialect.ident(&table.name, false);
    if table.schema.is_empty() || dialect.flat_schema() {
        name
    } else {
        format!("{}.{name}", dialect.ident(&table.schema, false))
    }
}

fn column(dialect: Dialect, name: &str, aliased: bool) -> String {
    if let Some((alias, col)) = name.split_once('.')
        && is_alias(alias)
    {
        return format!("{alias}.{}", dialect.ident(col, false));
    }
    let col = dialect.ident(name, false);
    if aliased { format!("t0.{col}") } else { col }
}

fn is_alias(s: &str) -> bool {
    s.len() > 1 && s.starts_with('t') && s[1..].bytes().all(|b| b.is_ascii_digit())
}

fn literal(dialect: Dialect, value: &str) -> String {
    let v = value.trim();
    if !v.is_empty() && (v.parse::<i64>().is_ok() || v.parse::<f64>().is_ok_and(f64::is_finite)) {
        v.to_string()
    } else {
        dialect.text_literal(value)
    }
}

fn condition(dialect: Dialect, column: &str, f: &Filter) -> String {
    let op = f.op.label();
    match f.op {
        Op::IsNull | Op::IsNotNull => format!("{column} {op}"),
        Op::Like | Op::NotLike => format!("{column} {op} {}", dialect.text_literal(&f.value)),
        Op::In => {
            let items: Vec<_> = f
                .value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| literal(dialect, s))
                .collect();
            format!("{column} IN ({})", items.join(", "))
        }
        Op::Between => format!(
            "{column} BETWEEN {} AND {}",
            literal(dialect, &f.value),
            literal(dialect, &f.value2)
        ),
        _ => format!("{column} {op} {}", literal(dialect, &f.value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(schema: &str, name: &str) -> TableRef {
        TableRef {
            schema: schema.into(),
            name: name.into(),
        }
    }

    fn base(name: &str) -> Query {
        Query {
            table: Some(table("public", name)),
            ..Default::default()
        }
    }

    fn filter(column: &str, op: Op, value: &str) -> Filter {
        Filter {
            column: column.into(),
            op,
            value: value.into(),
            ..Default::default()
        }
    }

    #[test]
    fn empty_query_has_no_sql() {
        assert_eq!(Query::default().build(Dialect::Pg), "");
    }

    #[test]
    fn plain_select_qualifies_schema() {
        let mut q = base("users");
        assert_eq!(q.build(Dialect::Pg), "SELECT *\nFROM public.users");
        q.columns = vec!["id".into(), "Name".into()];
        assert_eq!(
            q.build(Dialect::Pg),
            "SELECT id, \"Name\"\nFROM public.users"
        );
    }

    #[test]
    fn flat_schema_dialects_drop_the_schema() {
        let mut q = base("order");
        q.columns = vec!["id".into()];
        assert_eq!(q.build(Dialect::Mysql), "SELECT id\nFROM `order`");
    }

    #[test]
    fn limit_uses_top_on_sql_server() {
        let mut q = base("users");
        q.limit = Some(10);
        q.distinct = true;
        assert_eq!(
            q.build(Dialect::Ms),
            "SELECT DISTINCT TOP 10 *\nFROM public.users"
        );
        assert_eq!(
            q.build(Dialect::Pg),
            "SELECT DISTINCT *\nFROM public.users\nLIMIT 10"
        );
    }

    #[test]
    fn joins_alias_every_table() {
        let mut q = base("orders");
        q.columns = vec!["id".into(), "t1.email".into()];
        q.joins = vec![
            Join {
                kind: JoinKind::Left,
                table: table("public", "users"),
                left: "user_id".into(),
                right: "id".into(),
            },
            Join {
                kind: JoinKind::Inner,
                table: table("crm", "teams"),
                left: "t1.team_id".into(),
                right: "id".into(),
            },
        ];
        q.filters = vec![filter("t2.name", Op::Eq, "core")];
        assert_eq!(
            q.build(Dialect::Pg),
            "SELECT t0.id, t1.email\nFROM public.orders AS t0\n\
             LEFT JOIN public.users AS t1 ON t0.user_id = t1.id\n\
             INNER JOIN crm.teams AS t2 ON t1.team_id = t2.id\n\
             WHERE t2.name = E'core'"
        );
    }

    #[test]
    fn literals_follow_value_shape() {
        let mut q = base("t");
        q.filters = vec![
            filter("a", Op::Gt, "42"),
            filter("b", Op::Le, "1.5"),
            filter("c", Op::Ne, "O'Brien"),
            filter("d", Op::Like, "12%"),
        ];
        assert_eq!(
            q.build(Dialect::Sqlite),
            "SELECT *\nFROM public.t\nWHERE a > 42\n  AND b <= 1.5\n  AND c <> 'O''Brien'\n  AND d LIKE '12%'"
        );
    }

    #[test]
    fn set_range_and_null_operators() {
        let mut q = base("t");
        q.filters = vec![
            filter("a", Op::In, "1, two ,3"),
            Filter {
                value2: "9".into(),
                ..filter("b", Op::Between, "1")
            },
            Filter {
                or: true,
                ..filter("c", Op::IsNull, "ignored")
            },
            filter("d", Op::IsNotNull, ""),
            filter("", Op::Eq, "skipped"),
        ];
        assert_eq!(
            q.build(Dialect::Ms),
            "SELECT *\nFROM public.t\nWHERE a IN (1, N'two', 3)\n  AND b BETWEEN 1 AND 9\n   OR c IS NULL\n  AND d IS NOT NULL"
        );
    }

    #[test]
    fn first_filter_ignores_or() {
        let mut q = base("t");
        q.filters = vec![Filter {
            or: true,
            ..filter("a", Op::Eq, "1")
        }];
        assert_eq!(q.build(Dialect::Pg), "SELECT *\nFROM public.t\nWHERE a = 1");
    }

    #[test]
    fn order_by_columns() {
        let mut q = base("t");
        q.order = vec![
            Sort {
                column: "a".into(),
                desc: false,
            },
            Sort {
                column: "select".into(),
                desc: true,
            },
        ];
        assert_eq!(
            q.build(Dialect::Mysql),
            "SELECT *\nFROM t\nORDER BY a, `select` DESC"
        );
    }

    #[test]
    fn text_is_escaped_per_dialect() {
        let mut q = base("t");
        q.filters = vec![filter("a", Op::Eq, "x'y")];
        assert!(q.build(Dialect::ClickHouse).ends_with("a = 'x\\'y'"));
        assert!(
            q.build(Dialect::Mysql)
                .ends_with("a = CONVERT(X'782779' USING utf8mb4)")
        );
    }
}
