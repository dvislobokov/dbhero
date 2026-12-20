//! Server-side table browsing. Only identifiers, typed comparisons and an
//! enumerated operation are accepted. SQL is generated in the source dialect.
use super::*;
use dbhero_core::Dialect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Equal,
    NotEqual,
    Contains,
    Greater,
    Less,
    AtLeast,
    AtMost,
    IsNull,
    NotNull,
}
impl Operator {
    pub const ALL: [Self; 9] = [
        Self::Equal,
        Self::NotEqual,
        Self::Contains,
        Self::Greater,
        Self::Less,
        Self::AtLeast,
        Self::AtMost,
        Self::IsNull,
        Self::NotNull,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "<>",
            Self::Greater => ">",
            Self::Less => "<",
            Self::AtLeast => ">=",
            Self::AtMost => "<=",
            Self::IsNull => "IS NULL",
            Self::NotNull => "IS NOT NULL",
            Self::Contains => tr::contains_text(),
        }
    }
    pub fn unary(self) -> bool {
        matches!(self, Self::IsNull | Self::NotNull)
    }
}

#[derive(Clone, Debug)]
pub struct Predicate {
    pub column: String,
    pub op: Operator,
    pub value: String,
    kind: Kind,
}
impl Predicate {
    fn cql(&self, t: &Table) -> Result<String> {
        let column = t
            .fields
            .iter()
            .find(|f| f.name == self.column)
            .context(tr::cql_filter())?;
        let value = self.value.trim();
        ensure!(
            !self.op.unary() && self.op != Operator::Contains && !self.value.contains('\0'),
            tr::cql_filter()
        );
        let literal = match column.ty.as_str() {
            "tinyint" | "smallint" | "int" | "bigint" | "counter" | "varint" | "decimal"
            | "double" | "float" => {
                ensure!(
                    value.parse::<serde_json::Number>().is_ok(),
                    tr::cql_filter()
                );
                value.to_string()
            }
            "boolean" => value
                .to_ascii_lowercase()
                .parse::<bool>()
                .map_err(|_| anyhow::anyhow!(tr::cql_filter()))?
                .to_string(),
            "uuid" | "timeuuid" => uuid::Uuid::parse_str(value)
                .context(tr::cql_filter())?
                .to_string(),
            "blob" => {
                let hex = value.strip_prefix("0x").context(tr::cql_filter())?;
                ensure!(
                    hex.len() % 2 == 0 && hex.bytes().all(|c| c.is_ascii_hexdigit()),
                    tr::cql_filter()
                );
                value.to_string()
            }
            "text" | "varchar" | "ascii" | "time" | "timestamp" | "date" | "inet" => {
                Dialect::Cassandra.text_literal(&self.value)
            }
            _ => bail!(tr::cql_filter()),
        };
        let op = if self.op == Operator::NotEqual {
            "!="
        } else {
            self.op.label()
        };
        Ok(format!("{} {op} {literal}", quote(&self.column)))
    }

    pub fn new(column: String, op: Operator, value: String) -> Self {
        Self {
            column,
            op,
            value,
            kind: Kind::Text,
        }
    }
    pub fn matching(column: &str, cell: &Cell) -> Self {
        Self {
            column: column.to_owned(),
            op: if cell.kind == Kind::Null {
                Operator::IsNull
            } else {
                Operator::Equal
            },
            value: cell.text.clone(),
            kind: cell.kind,
        }
    }
    fn sql(&self, d: Dialect) -> Result<String> {
        let id = d.ident(&self.column, true);
        let op = self.op.label();
        if self.op.unary() {
            return Ok(format!("{id} {op}"));
        }
        ensure!(!self.value.contains('\0'), tr::bad_value(&self.column));
        if self.op == Operator::Contains {
            if d == Dialect::ClickHouse {
                return Ok(format!(
                    "position(toString({id}), {}) > 0",
                    d.text_literal(&self.value)
                ));
            }
            let field = match d {
                Dialect::Ms => format!("CAST({id} AS nvarchar(max))"),
                Dialect::Maria | Dialect::Mysql => format!("CAST({id} AS CHAR)"),
                _ => format!("CAST({id} AS TEXT)"),
            };
            let mut escaped = self
                .value
                .replace('!', "!!")
                .replace('%', "!%")
                .replace('_', "!_");
            if d == Dialect::Ms {
                escaped = escaped.replace('[', "![");
            }
            return Ok(format!(
                "{field} LIKE {} ESCAPE '!'",
                d.text_literal(&format!("%{escaped}%"))
            ));
        }
        let value = match self.kind {
            Kind::Binary if d != Dialect::Pg => {
                let hex = self
                    .value
                    .strip_prefix("0x")
                    .context(tr::bad_value(&self.column))?;
                ensure!(
                    hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                    tr::bad_value(&self.column)
                );
                if d == Dialect::Ms {
                    format!("0x{hex}")
                } else if d == Dialect::DuckDb {
                    format!("unhex('{hex}')")
                } else {
                    format!("X'{hex}'")
                }
            }
            Kind::Bool if d == Dialect::Ms => {
                if self.value == "t" {
                    "1".into()
                } else {
                    "0".into()
                }
            }
            _ => d.text_literal(&self.value),
        };
        Ok(format!("{id} {op} {value}"))
    }
}
#[derive(Clone, Debug, Default)]
pub struct Browse {
    #[cfg(feature = "mongo")]
    pub(crate) document_fields: Vec<String>,
    #[cfg(feature = "cassandra")]
    pub(crate) cql: Option<drivers::cassandra::Cursors>,
    pub order: Option<(String, bool)>,
    pub filters: Vec<Predicate>,
    pub stable: bool,
    pub primary_desc: bool,
}

impl Browse {
    pub fn filtered(filters: Vec<Predicate>) -> Self {
        Self {
            filters,
            ..Default::default()
        }
    }

    pub fn request(mut self, source: &Source, t: &Table, limit: usize) -> Result<Read> {
        #[cfg(feature = "mongo")]
        if source.dialect() == Dialect::Mongo {
            return drivers::mongo::request(self, source, t, limit);
        }
        let cql = source.dialect() == Dialect::Cassandra;
        #[cfg(feature = "cassandra")]
        {
            self.cql = cql.then(Default::default);
        }
        let mut sql = format!("SELECT * FROM {}", source.table_name(&t.schema, &t.name));
        let filters = self
            .filters
            .iter()
            .map(|f| {
                if cql {
                    f.cql(t)
                } else {
                    f.sql(source.dialect())
                }
            })
            .collect::<Result<Vec<_>>>()?;
        if !filters.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&filters.join(" AND "));
        }
        let mut order = vec![];
        if let Some((column, desc)) = &self.order {
            order.push(format!(
                "{} {}",
                source.ident(column),
                if *desc { "DESC" } else { "ASC" }
            ));
        }
        // CQL only permits explicit clustering order within a partition.
        for column in t.primary.iter().filter(|_| !cql) {
            if !self.order.as_ref().is_some_and(|(key, _)| key == column) {
                let id = source.ident(column);
                order.push(if self.primary_desc {
                    format!("{id} DESC")
                } else {
                    id
                });
            }
        }
        // A MergeTree primary key orders parts but does not enforce uniqueness.
        self.stable = !t.primary.is_empty() && source.dialect() != Dialect::ClickHouse;
        if order.is_empty() && source.dialect() == Dialect::Ms {
            order.push("(SELECT NULL)".into());
        }
        if !order.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&order.join(", "));
        }
        Ok(Read {
            sql,
            limit,
            browse: Some(self),
            ..Default::default()
        })
    }
    pub fn related(link: &Link, grid: &Grid, row: usize) -> Option<Self> {
        let values = grid.rows.get(row)?;
        if link.columns.is_empty() {
            return None;
        }
        let mut filters = Vec::new();
        for (local, remote) in &link.columns {
            let col = grid.columns.iter().position(|c| c == local)?;
            let cell = values.get(col)?;
            if cell.kind == Kind::Null {
                return None;
            }
            filters.push(Predicate::matching(remote, cell));
        }
        Some(Self {
            filters,
            ..Self::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_pages_and_safe_filters() -> Result<()> {
        let src = Source::demo();
        let t = src.describe("main", "customers")?;
        let mut q = Browse {
            order: Some(("orders".into(), true)),
            ..Default::default()
        };
        let mut req = q.clone().request(&src, &t, 2)?;
        assert!(req.sql.ends_with("ORDER BY \"orders\" DESC, \"id\""));
        let page = src.page(req.clone(), &Cancel::default())?;
        req.offset = 2;
        let next = src.page(req, &Cancel::default())?;
        assert!(page.truncated && next.truncated);
        assert!(
            next.rows
                .iter()
                .all(|row| page.rows.iter().all(|other| row[0].text != other[0].text))
        );
        for value in ["%", "_", "!' OR 1=1 --", "' UNION SELECT 1;--"] {
            q.filters = vec![Predicate::new(
                "name".into(),
                Operator::Contains,
                value.into(),
            )];
            assert!(
                src.page(q.clone().request(&src, &t, 10)?, &Cancel::default())?
                    .rows
                    .is_empty()
            );
        }
        Ok(())
    }
    #[test]
    fn reverse_primary_order_preserves_pages_and_custom_sort() -> Result<()> {
        let source = Source::demo();
        let table = source.describe("main", "customers")?;
        let mut b = Browse {
            primary_desc: true,
            ..Default::default()
        };
        let mut query = b.clone().request(&source, &table, 2)?;
        assert!(query.sql.ends_with("ORDER BY \"id\" DESC"));
        let a = source.page(query.clone(), &Cancel::default())?;
        query.offset = 2;
        let b_page = source.page(query, &Cancel::default())?;
        assert!(a.rows[1][0].parse::<i64>()? > b_page.rows[0][0].parse::<i64>()?);
        b.order = Some(("id".into(), false));
        assert!(
            b.request(&source, &table, 2)?
                .sql
                .ends_with("ORDER BY \"id\" ASC")
        );
        Ok(())
    }

    #[test]
    fn implicit_composite_key_both_directions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("relations.db");
        Connection::open(&path)?.execute_batch(
            "
            CREATE TABLE parent(b text, a int, PRIMARY KEY(a,b));
            CREATE TABLE child(x int,y text,FOREIGN KEY(x,y) REFERENCES parent);
            INSERT INTO parent VALUES('a',1),('b',1);
            INSERT INTO child VALUES(1,'b'),(NULL,'b');",
        )?;
        let src = Source::File(path);
        let child = src.describe("main", "child")?;
        let parent = src.describe("main", "parent")?;
        let rows = src.query("SELECT * FROM child ORDER BY rowid")?;
        assert!(Browse::related(&child.links[0], &rows, 1).is_none());
        let target = Browse::related(&child.links[0], &rows, 0).unwrap();
        let data = src.page(target.request(&src, &parent, 50)?, &Cancel::default())?;
        assert_eq!(data.rows.len(), 1);
        assert_eq!(data.rows[0][0], "b");
        let back = Browse::related(&parent.links[0], &data, 0).unwrap();
        let data = src.page(back.request(&src, &child, 50)?, &Cancel::default())?;
        assert_eq!(data.rows.len(), 1);
        assert_eq!(data.rows[0][0], "1");
        Ok(())
    }
}
