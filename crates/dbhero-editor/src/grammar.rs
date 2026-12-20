use super::{Dialect::*, Index, K, Mode, Query, Suggestions, db};
use dbhero_core::i18n as tr;
use std::time::Instant;

impl Suggestions {
    fn words(&mut self, words: &str) {
        for w in words.split('|') {
            if self.accepts(w) {
                let language = if self.d == Cassandra { "CQL" } else { "SQL" };
                self.add(w, w.into(), K::KEYWORD, language, None);
            }
        }
    }
    fn tail(&mut self) {
        if self.d == ClickHouse {
            self.words("SETTINGS|FORMAT");
        }
        if self.d != Ms {
            self.words("LIMIT");
        }
        if self.d == Pg {
            self.words("OFFSET|FETCH FIRST");
        }
        self.words("UNION|UNION ALL");
        if !self.d.mysql() {
            self.words("EXCEPT|INTERSECT");
        }
    }
    fn conditions(&mut self) {
        self.words("AND|OR|IS NULL|IS NOT NULL|IN|NOT IN|BETWEEN|LIKE|NOT LIKE");
        if matches!(self.d, Pg | DuckDb) {
            self.words("ILIKE|IS DISTINCT FROM|SIMILAR TO");
        }
        if self.d.mysql() {
            self.words("REGEXP");
        }
        if self.d == Sqlite {
            self.words("GLOB|MATCH");
        }
    }
    fn joins(&mut self) {
        self.words("JOIN|LEFT JOIN|INNER JOIN|RIGHT JOIN|CROSS JOIN");
        if self.d == ClickHouse {
            self.words("ANY LEFT JOIN|ASOF JOIN|ARRAY JOIN");
        }
        if !self.d.mysql() {
            self.words("FULL JOIN");
        }
        if self.d == Ms {
            self.words("CROSS APPLY|OUTER APPLY");
        }
    }
    fn cql(&mut self, q: &Query) -> Mode {
        use Mode::*;
        let k = q.key(0);
        match k {
            "" => self.words("SELECT|INSERT INTO|UPDATE|DELETE FROM|BEGIN BATCH|BEGIN UNLOGGED BATCH|BEGIN COUNTER BATCH|APPLY BATCH|CREATE|ALTER|DROP|TRUNCATE TABLE|DESCRIBE|USE|GRANT|REVOKE|LIST ROLES"),
            "CREATE" | "ALTER" | "DROP" => self.words("KEYSPACE|TABLE|TYPE|INDEX|MATERIALIZED VIEW|FUNCTION|AGGREGATE|ROLE"),
            "DESCRIBE" => self.words("KEYSPACE|KEYSPACES|TABLE|TABLES|TYPE|TYPES|FUNCTION|AGGREGATE|MATERIALIZED VIEW|SCHEMA"),
            "SELECT" => { self.words("JSON|DISTINCT|* FROM"); return Expr; }
            "INSERT" => self.words("INTO"),
            "USING" => self.words("TTL|TIMESTAMP"),
            "PER" => self.words("PARTITION LIMIT"),
            "PARTITION" if q.key(1)=="PER" => self.words("LIMIT"),
            "ALLOW" => self.words("FILTERING"),
            "ORDER" | "GROUP" => self.words("BY"),
            "BEGIN" => self.words("BATCH|UNLOGGED BATCH|COUNTER BATCH"),
            "APPLY" => self.words("BATCH"),
            "IF" => self.words("EXISTS|NOT EXISTS"),
            _ => match q.clause() {
                "SELECT" => { self.words("FROM|AS");return Expr; }
                "FROM" => self.words("WHERE|GROUP BY|ORDER BY|PER PARTITION LIMIT|LIMIT|ALLOW FILTERING"),
                "WHERE" => { self.words("AND|IN|CONTAINS|CONTAINS KEY|GROUP BY|ORDER BY|PER PARTITION LIMIT|LIMIT|ALLOW FILTERING|IF EXISTS");return Expr; }
                "GROUP" | "ORDER" => {self.words("ASC|DESC|LIMIT|ALLOW FILTERING");return Expr;}
                "LIMIT" => self.words("ALLOW FILTERING"),
                _ => {self.words("SET|WHERE|VALUES|USING TTL|USING TIMESTAMP|IF NOT EXISTS|IF EXISTS|PRIMARY KEY");return Expr;}
            }
        }
        Only
    }

    pub(super) fn syntax(&mut self, q: &Query) -> Mode {
        use Mode::*;
        let clause = q.clause();
        let k = q.key(0);
        let last = if q.qualifier.is_some() { q.key(2) } else { k };
        let typing = !q.prefix.is_empty();
        let in_column_definition = q.nested
            && q.before.first().is_some_and(|t| t.key == "CREATE")
            && q.before.get(1).is_some_and(|t| t.key == "TABLE")
            && matches!(q.key(1), "(" | ",");
        if in_column_definition
            || self.d == Ms && k == "(" && matches!(q.key(1), "CONVERT" | "TRY_CONVERT")
            || last == "::" && self.d == Pg
            || last == "AS" && q.nested && q.before.iter().rev().any(|t| t.key == "CAST")
            || last == "TYPE"
        {
            return Type;
        }
        if matches!(last, "CALL" | "EXEC" | "EXECUTE") {
            return Procedure;
        }
        if last == "COLLATE" {
            return Collation;
        }
        if matches!(
            last,
            "FROM" | "JOIN" | "UPDATE" | "INTO" | "TABLE" | "APPLY" | "DESCRIBE" | "TRUNCATE"
        ) || last == "," && !q.nested && matches!(clause, "FROM" | "JOIN")
        {
            return Table;
        }
        if q.qualifier.is_some() {
            return Expr;
        }
        if self.d == Cassandra {
            return self.cql(q);
        }
        if k.is_empty() {
            if self.d == ClickHouse {
                self.words("SELECT|WITH|INSERT INTO|DELETE FROM|CREATE|ALTER TABLE|DROP|TRUNCATE TABLE|DESCRIBE TABLE|SHOW TABLES|SHOW DATABASES|SHOW CREATE TABLE|EXPLAIN|EXPLAIN PIPELINE|EXPLAIN indexes = 1|OPTIMIZE TABLE|USE|SET|SYSTEM");
                return Only;
            }
            self.words("SELECT|WITH|INSERT INTO|UPDATE|DELETE FROM|CREATE|ALTER|DROP");
            match self.d {
                Pg => self.words("EXPLAIN|EXPLAIN ANALYZE|CALL|VALUES|SHOW|BEGIN|COMMIT|ROLLBACK"),
                Sqlite => self
                    .words("EXPLAIN QUERY PLAN|PRAGMA|VALUES|REPLACE INTO|BEGIN|COMMIT|ROLLBACK"),
                DuckDb => self.words(
                    "EXPLAIN|EXPLAIN ANALYZE|DESCRIBE|SUMMARIZE|PRAGMA|VALUES|COPY|ATTACH|SET|BEGIN|COMMIT|ROLLBACK",
                ),
                Ms => self.words("EXEC|DECLARE|SET|MERGE INTO|BEGIN TRANSACTION|COMMIT|ROLLBACK"),
                _ => self.words(
                    "SHOW|DESCRIBE|EXPLAIN|CALL|REPLACE INTO|START TRANSACTION|COMMIT|ROLLBACK",
                ),
            }
            if self.d == Pg && self.prefix.starts_with("pg") && self.items.is_empty() {
                return Expr;
            }
            return Only;
        }
        match k {
            "FORMAT" if self.d == ClickHouse => {
                self.words("JSON|JSONEachRow|JSONCompact|CSV|CSVWithNames|TabSeparated|PrettyCompact|Vertical");
                return Only;
            }
            "ENGINE" if self.d == ClickHouse => {
                self.words("= MergeTree|= ReplacingMergeTree|= AggregatingMergeTree|= SummingMergeTree|= Memory|= Distributed");
                return Only;
            }
            "EXPLAIN" if self.d == ClickHouse => {
                self.words("PIPELINE|PLAN|AST|SYNTAX|indexes = 1|SELECT");
                return Only;
            }
            "GROUP" | "ORDER" | "PARTITION" => {
                self.words("BY");
                return Only;
            }
            "LEFT" | "RIGHT" | "FULL" | "INNER" | "CROSS" | "NATURAL" => {
                self.words("JOIN");
                if matches!(k, "LEFT" | "RIGHT" | "FULL") {
                    self.words("OUTER JOIN");
                }
                return Only;
            }
            "ALL" if matches!(q.key(1), "UNION" | "EXCEPT" | "INTERSECT") => {
                self.words("SELECT");
                return Only;
            }
            "UNION" | "EXCEPT" | "INTERSECT" => {
                self.words("SELECT|ALL SELECT");
                return Only;
            }
            "INSERT" | "MERGE" => {
                self.words("INTO");
                return Only;
            }
            "DELETE" => {
                self.words("FROM");
                return Only;
            }
            "CREATE" | "ALTER" | "DROP" => {
                if self.d == ClickHouse {
                    self.words(
                        "TABLE|VIEW|MATERIALIZED VIEW|DATABASE|DICTIONARY|FUNCTION|USER|ROLE",
                    );
                    return Only;
                }
                self.words("TABLE|VIEW|INDEX|TRIGGER");
                if self.d != Sqlite {
                    self.words("SCHEMA|FUNCTION|PROCEDURE|DATABASE");
                }
                return Only;
            }
            "SELECT" => {
                self.words("*|DISTINCT|ALL|CASE WHEN|NULL");
                if self.d == Ms {
                    self.words("TOP");
                }
                if self.d == Pg {
                    self.words("DISTINCT ON");
                }
                return Expr;
            }
            "HAVING" => {
                self.words("NOT");
                return Expr;
            }
            "WHERE" | "PREWHERE" | "AND" | "OR" | "ON" | "WHEN" => {
                self.words("EXISTS|NOT EXISTS|NOT|CASE WHEN");
                return Expr;
            }
            "BY" | "," | "DISTINCT" | "THEN" | "ELSE" | "SET" | "RETURNING" | "=" | ">" | "<"
            | "+" | "-" | "/" | "%" | "|" | "IN" | "BETWEEN" | "LIKE" | "ILIKE" | "NOT" => {
                return Expr;
            }
            "(" => {
                if matches!(
                    q.key(1),
                    "AS" | "FROM" | "JOIN" | "EXISTS" | "IN" | "WHERE" | "UNION" | "SELECT" | ""
                ) {
                    self.words("SELECT|WITH");
                }
                if q.key(1) == "COUNT" {
                    self.words("*|DISTINCT");
                }
                if q.key(1) == "OVER" {
                    self.words("PARTITION BY|ORDER BY");
                    return Only;
                }
                return Expr;
            }
            "AS" => {
                if clause.is_empty() {
                    self.words("(SELECT");
                }
                return Only;
            }
            "IS" => {
                self.words("NULL|NOT NULL");
                return Only;
            }
            "CASE" => {
                self.words("WHEN");
                return Expr;
            }
            "LIMIT" | "OFFSET" | "TOP" => return Only,
            _ if self.d == Ms && q.key(1) == "TOP" => return Expr,
            _ => {}
        }
        if q.nested {
            if q.before.iter().rev().any(|t| t.key == "CAST") {
                self.words("AS");
            }
            if q.before.iter().rev().any(|t| t.key == "OVER") {
                self.words("ORDER BY|ROWS BETWEEN|ASC|DESC");
            }
            return Only;
        }
        match clause {
            "SELECT" => {
                self.words("FROM");
                if k != "*" {
                    self.words("AS|COLLATE");
                }
                if k == ")" {
                    self.words("OVER");
                    if matches!(self.d, Pg | Sqlite | DuckDb) {
                        self.words("FILTER");
                    }
                }
            }
            "FROM" | "JOIN" | "ON" => {
                if self.d == ClickHouse && clause == "FROM" {
                    self.words("PREWHERE|FINAL|SAMPLE");
                }
                if clause == "JOIN" {
                    self.words("ON");
                    if self.d != Ms {
                        self.words("USING");
                    }
                }
                if clause == "ON" {
                    self.conditions();
                }
                if matches!(clause, "FROM" | "JOIN") {
                    self.words("AS");
                }
                self.words("WHERE");
                self.joins();
                self.words("GROUP BY|ORDER BY");
                self.tail();
            }
            "PREWHERE" if self.d == ClickHouse => {
                self.words("WHERE|GROUP BY|ORDER BY");
                self.conditions();
                self.tail();
            }
            "WHERE" => {
                self.words("GROUP BY|ORDER BY");
                self.conditions();
                self.tail();
            }
            "GROUP" => {
                self.words("HAVING|ORDER BY");
                self.tail();
            }
            "HAVING" => {
                self.words("ORDER BY");
                self.conditions();
                self.tail();
            }
            "ORDER" => {
                if !matches!(k, "ASC" | "DESC") {
                    self.words("ASC|DESC");
                }
                if matches!(self.d, Pg | Sqlite | DuckDb) {
                    self.words("NULLS FIRST|NULLS LAST");
                }
                if self.d == Ms {
                    self.words("OFFSET");
                } else {
                    self.tail();
                }
            }
            "LIMIT" if self.d == ClickHouse => self.words("BY|OFFSET|SETTINGS|FORMAT"),
            "LIMIT" if self.d != Ms => self.words("OFFSET"),
            "UPDATE" => self.words("SET"),
            "INTO" => self.words("VALUES|SELECT"),
            "SET" | "VALUES" => {
                if clause == "SET" {
                    self.words("WHERE");
                }
                if matches!(self.d, Pg | Sqlite | Maria | DuckDb) {
                    self.words("RETURNING");
                }
            }
            _ => self.words("SELECT"),
        }
        if typing
            && self.items.is_empty()
            && matches!(clause, "SELECT" | "WHERE" | "HAVING")
            && k == "*"
        {
            return Expr;
        }
        Only
    }
    pub(super) fn builtins(&mut self, mode: Mode, q: &Query) {
        if self.quoted {
            return;
        }
        if mode == Mode::Type {
            let types = match self.d {
                Pg => {
                    "integer bigint smallint numeric decimal real boolean text varchar char bytea uuid date time timestamp timestamptz interval json jsonb inet xml"
                }
                Sqlite => "INTEGER REAL TEXT BLOB NUMERIC",
                DuckDb => {
                    "INTEGER BIGINT SMALLINT TINYINT HUGEINT UBIGINT DECIMAL DOUBLE REAL BOOLEAN VARCHAR BLOB DATE TIME TIMESTAMP TIMESTAMPTZ INTERVAL UUID JSON LIST STRUCT MAP UNION ENUM BIT"
                }
                Ms => {
                    "int bigint bit tinyint decimal numeric float money varchar nvarchar nchar varbinary datetime datetime2 date time uniqueidentifier xml"
                }
                Mysql | Maria => {
                    "INT INTEGER BIGINT SMALLINT TINYINT DECIMAL DOUBLE BOOLEAN CHAR VARCHAR TEXT BLOB BINARY UNSIGNED SIGNED DATE TIME DATETIME TIMESTAMP JSON"
                }
                ClickHouse => {
                    "UInt8 UInt16 UInt32 UInt64 UInt128 UInt256 Int8 Int16 Int32 Int64 Int128 Int256 Decimal Float32 Float64 Bool String FixedString Date Date32 DateTime DateTime64 UUID IPv4 IPv6 Enum8 Enum16 Array Tuple Map Nullable LowCardinality JSON Variant Dynamic AggregateFunction SimpleAggregateFunction"
                }
                Cassandra => {
                    "ascii bigint blob boolean counter date decimal double duration float inet int smallint text time timestamp timeuuid tinyint uuid varchar varint list set map tuple frozen vector"
                }
                Mongo | Redis => "",
            };
            for ty in types.split_whitespace() {
                self.add(ty, ty.into(), K::TYPE_PARAMETER, tr::type_hint(), None);
            }
        }
        if mode != Mode::Expr {
            return;
        }
        let extra = match self.d {
            Pg => {
                "date_trunc date_part now current_database current_schema string_agg array_agg jsonb_agg jsonb_build_object jsonb_extract_path generate_series unnest to_char to_timestamp"
            }
            Sqlite => {
                "strftime datetime julianday ifnull group_concat json_extract json_object json_array typeof instr hex"
            }
            DuckDb => {
                "strftime strptime date_trunc date_part date_diff epoch_ms list_aggregate list_transform unnest generate_series string_agg regexp_matches struct_pack read_csv read_parquet read_json"
            }
            Ms => {
                "GETDATE GETUTCDATE DATEADD DATEDIFF DATENAME DATEPART ISNULL IIF CONVERT TRY_CONVERT TRY_CAST NEWID LEN CHARINDEX STRING_AGG STRING_SPLIT JSON_VALUE JSON_QUERY ROW_NUMBER"
            }
            Mysql => {
                "NOW DATE_FORMAT IF IFNULL GROUP_CONCAT JSON_EXTRACT JSON_OBJECT JSON_ARRAYAGG CHAR_LENGTH LAST_INSERT_ID UUID FIND_IN_SET UNIX_TIMESTAMP STR_TO_DATE"
            }
            Maria => {
                "NOW DATE_FORMAT IF IFNULL GROUP_CONCAT JSON_EXTRACT JSON_OBJECT JSON_ARRAYAGG CHAR_LENGTH LAST_INSERT_ID UUID FIND_IN_SET UNIX_TIMESTAMP STR_TO_DATE JSON_DETAILED NVL"
            }
            ClickHouse => {
                "currentDatabase toDate toDateTime toDateTime64 toStartOfDay toStartOfHour toStartOfMonth toUInt64 toString now today yesterday dateDiff arrayJoin groupArray uniqExact countIf sumIf argMax argMin multiIf ifNull JSONExtractString quantile"
            }
            Cassandra => {
                "COUNT SUM MIN MAX AVG CAST token writetime ttl now uuid currentTimestamp currentTimeUUID currentDate currentTime minTimeuuid maxTimeuuid toDate toTimestamp toUnixTimestamp toJson fromJson blobAsInt intAsBlob"
            }
            Mongo | Redis => "",
        };
        let clause = q.clause();
        let common = if self.d == Cassandra {
            ""
        } else {
            "COUNT SUM AVG MIN MAX COALESCE NULLIF CAST LOWER UPPER TRIM ROUND ABS LENGTH SUBSTRING ROW_NUMBER DENSE_RANK RANK LEAD LAG"
        };
        for name in common.split_whitespace().chain(extra.split_whitespace()) {
            if matches!(clause, "ON" | "WHERE" | "PREWHERE" | "GROUP")
                && matches!(
                    name,
                    "COUNT"
                        | "SUM"
                        | "AVG"
                        | "MIN"
                        | "MAX"
                        | "array_agg"
                        | "groupArray"
                        | "uniqExact"
                        | "countIf"
                        | "sumIf"
                        | "argMax"
                        | "argMin"
                        | "quantile"
                        | "jsonb_agg"
                        | "string_agg"
                        | "GROUP_CONCAT"
                        | "group_concat"
                        | "STRING_AGG"
                        | "JSON_ARRAYAGG"
                )
            {
                continue;
            }
            if !matches!(clause, "SELECT" | "ORDER")
                && matches!(name, "ROW_NUMBER" | "DENSE_RANK" | "RANK" | "LEAD" | "LAG")
            {
                continue;
            }
            if self.routine_rank(name).is_none() || self.d == Ms && name == "LENGTH" {
                continue;
            }
            let no_args = matches!(
                name,
                "now"
                    | "uuid"
                    | "currentTimestamp"
                    | "currentTimeUUID"
                    | "currentDate"
                    | "currentTime"
                    | "currentDatabase"
                    | "today"
                    | "yesterday"
                    | "current_database"
                    | "current_schema"
                    | "GETDATE"
                    | "GETUTCDATE"
                    | "NEWID"
                    | "UUID"
                    | "NOW"
                    | "RANK"
                    | "ROW_NUMBER"
                    | "DENSE_RANK"
                    | "LAST_INSERT_ID"
            );
            let suffix = if q.has_paren {
                ""
            } else if no_args {
                "()"
            } else {
                "("
            };
            let signature = super::signature::builtin_arguments(&name.to_ascii_uppercase(), self.d)
                .map(|args| format!("{name}({args})"));
            self.add(
                name,
                format!("{name}{suffix}"),
                K::FUNCTION,
                tr::function_hint(),
                signature,
            );
        }
    }
    pub(super) fn mongo(&mut self, q: &Query) {
        let key = q.key(0);
        let (names, detail) = if q.prefix.starts_with('$') || key == "{" {
            (
                "$match $project $group $sort $limit $skip $lookup $unwind $addFields $set $count $facet $sum $avg $min $max $push $in $nin $gt $gte $lt $lte $ne $eq $and $or $not $exists $regex $expr $type $elemMatch",
                tr::operator_hint(),
            )
        } else if key == "." && q.key(1) == "SESSION" {
            (
                "startTransaction commitTransaction abortTransaction",
                "MongoDB",
            )
        } else if key == "." && (q.key(1) == "DB" || q.key(4) == "GETSIBLINGDB") {
            (
                "getCollection getCollectionNames getCollectionInfos runCommand stats version getName getSiblingDB createCollection dropDatabase",
                tr::database_hint(),
            )
        } else if key == "." && q.key(1) == ")" && q.key(4) != "GETCOLLECTION" {
            (
                "sort limit skip project hint explain toArray batchSize pretty",
                tr::cursor_hint(),
            )
        } else if key == "." {
            (
                "find findOne aggregate countDocuments estimatedDocumentCount distinct getIndexes insertOne insertMany updateOne updateMany replaceOne deleteOne deleteMany createIndex dropIndex drop",
                tr::collection_hint(),
            )
        } else {
            (
                "db session use ObjectId ISODate NumberDecimal NumberLong NumberInt UUID BinData",
                "mongosh",
            )
        };
        for name in names.split_whitespace() {
            let suffix = if name.starts_with('$') {
                ": "
            } else if matches!(name, "db" | "session" | "use") || q.has_paren {
                ""
            } else {
                "("
            };
            self.add(name, format!("{name}{suffix}"), K::METHOD, detail, None);
        }
    }
}

impl Index {
    // The catalog already knows collection names. Fetch a bounded field
    // sample only in a document context on the completion worker.
    pub(super) fn mongo_names(&self, q: &Query, scope: Option<&str>, out: &mut Suggestions) {
        let quoted = |key: &str| serde_json::Value::from(key).to_string();
        let bare = |s: &str| {
            s.starts_with(|c: char| c.is_alphabetic() || c == '_')
                && s.chars().all(|c| c.is_alphanumeric() || c == '_')
        };
        let mut tokens = q.before.as_slice();
        let mut db = scope.or_else(|| self.default_path.first().map(String::as_str));
        let literal = |s: &str| {
            serde_json::from_str::<String>(s)
                .ok()
                .or_else(|| s.strip_prefix('\'')?.strip_suffix('\'').map(str::to_owned))
        };
        let explicit;
        if tokens.len() >= 6 && tokens[2].key == "GETSIBLINGDB" {
            explicit = literal(&tokens[4].name);
            db = explicit.as_deref();
            tokens = &tokens[6..];
        } else if tokens.first().is_some_and(|t| t.key == "DB") {
            tokens = &tokens[1..];
        } else {
            return;
        }
        if let [dot] = tokens
            && dot.key == "."
        {
            for ((schema, name), kind) in &self.tables {
                if db.is_some_and(|d| d != schema) || !out.accepts(name) {
                    continue;
                }
                let insert = if bare(name) {
                    name.clone()
                } else {
                    format!("getCollection({})", quoted(name))
                };
                out.add(
                    name,
                    insert,
                    K::CLASS,
                    &format!("{schema} · {}", db::label(kind)),
                    None,
                );
                if out.full() {
                    break;
                }
            }
            return;
        }
        if !matches!(q.key(0), "{" | ",") || q.prefix.starts_with('$') {
            return;
        }
        let collection = match tokens {
            [_, name, _, s, ..] if name.key == "GETCOLLECTION" => literal(&s.name),
            [dot, name, ..] if dot.key == "." => Some(name.name.clone()),
            [open, s, ..] if open.key == "[" => literal(&s.name),
            _ => None,
        };
        let Some((id, _)) = self.tables.iter().find(|((schema, name), _)| {
            db.is_none_or(|d| d == schema) && collection.as_ref() == Some(name)
        }) else {
            return;
        };
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        if !cache.columns.contains_key(id) && cache.ready() {
            if cache.columns.len() >= 128 {
                cache.columns.clear();
            }
            match self.source.editor_columns(std::slice::from_ref(id)) {
                Ok(mut cols) => {
                    cache
                        .columns
                        .insert(id.clone(), cols.pop().unwrap_or_default());
                }
                Err(_) => cache.retry = Some(Instant::now()),
            }
        }
        if let Some(fields) = cache.columns.get(id) {
            for (name, ty) in fields {
                let key = if bare(name) {
                    name.clone()
                } else {
                    quoted(name)
                };
                out.add(name, format!("{key}: "), K::FIELD, ty, None);
            }
        }
    }
}
