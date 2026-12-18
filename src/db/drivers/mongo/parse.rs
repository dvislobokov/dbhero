//! Parse command documents and a finite set of mongosh calls. No JavaScript
//! runtime, process execution or evaluation of expressions on the local machine.
//! Build BSON in input order. The first key determines the server command.
use super::*;
use bson::{DateTime, Decimal128, oid::ObjectId};

#[derive(Debug)]
pub(super) enum Action {
    Use(String),
    Name,
    Start,
    Commit,
    Abort,
    Command {
        database: Option<String>,
        command: Document,
    },
}

struct Parser<'s> {
    rest: &'s str,
    len: usize,
}

impl<'s> Parser<'s> {
    fn error(&self) -> anyhow::Error {
        anyhow::anyhow!(tr::mongo_syntax(self.len - self.rest.len() + 1))
    }

    fn space(&mut self) -> Result<()> {
        loop {
            self.rest = self.rest.trim_start();
            if self.rest.starts_with("//") || self.rest.starts_with("--") {
                self.rest = self.rest.split_once('\n').map_or("", |(_, tail)| tail);
            } else if let Some(after) = self.rest.strip_prefix("/*") {
                self.rest = after.split_once("*/").ok_or_else(|| self.error())?.1;
            } else {
                return Ok(());
            }
        }
    }

    fn take(&mut self, ch: char) -> Result<bool> {
        self.space()?;
        if let Some(after) = self.rest.strip_prefix(ch) {
            self.rest = after;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn expect(&mut self, ch: char) -> Result<()> {
        ensure!(self.take(ch)?, self.error());
        Ok(())
    }

    fn word(&mut self) -> Result<&'s str> {
        self.space()?;
        let i = self
            .rest
            .find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '$' | '-'))
            .unwrap_or(self.rest.len());
        ensure!(i > 0, self.error());
        let (word, rest) = self.rest.split_at(i);
        self.rest = rest;
        Ok(word)
    }

    fn string(&mut self) -> Result<String> {
        self.space()?;
        let delimiter = self.rest.chars().next().ok_or_else(|| self.error())?;
        ensure!(matches!(delimiter, '\'' | '"'), self.error());
        let mut raw = String::from("\"");
        let mut escaped = false;
        for (i, c) in self.rest.char_indices().skip(1) {
            if escaped {
                if c == '\'' && delimiter == '\'' {
                    raw.push(c);
                } else {
                    raw.push('\\');
                    raw.push(c);
                }
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == delimiter {
                self.rest = &self.rest[i + 1..];
                raw.push('"');
                return serde_json::from_str(&raw).map_err(|_| self.error());
            } else {
                if c == '"' {
                    raw.push('\\');
                }
                raw.push(c);
            }
        }
        Err(self.error())
    }

    fn key(&mut self) -> Result<String> {
        self.space()?;
        if self.rest.starts_with(['\'', '"']) {
            self.string()
        } else {
            Ok(self.word()?.to_string())
        }
    }

    fn object(&mut self, depth: usize) -> Result<Document> {
        self.expect('{')?;
        let mut doc = Document::new();
        while !self.take('}')? {
            let name = self.key()?;
            ensure!(
                !name.contains('\0') && !doc.contains_key(&name),
                self.error()
            );
            self.expect(':')?;
            let value = self.value(depth + 1)?;
            doc.insert(name, value);
            if !self.take(',')? {
                self.expect('}')?;
                break;
            }
        }
        Ok(doc)
    }

    fn list(&mut self, end: char, depth: usize) -> Result<Vec<Bson>> {
        let mut args = Vec::new();
        while !self.take(end)? {
            args.push(self.value(depth + 1)?);
            if !self.take(',')? {
                self.expect(end)?;
                break;
            }
        }
        Ok(args)
    }

    fn args(&mut self, depth: usize) -> Result<Vec<Bson>> {
        self.expect('(')?;
        self.list(')', depth)
    }

    fn regex(&mut self) -> Result<Bson> {
        let mut escaped = false;
        let mut class = false;
        for (i, c) in self.rest.char_indices().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                '[' => class = true,
                ']' => class = false,
                '/' if !class => {
                    let pattern = self.rest[1..i].replace("\\/", "/");
                    self.rest = &self.rest[i + 1..];
                    let n = self
                        .rest
                        .bytes()
                        .take_while(|c| c.is_ascii_alphabetic())
                        .count();
                    let options = self.rest[..n].to_string();
                    self.rest = &self.rest[n..];
                    return Ok(Bson::RegularExpression(bson::Regex {
                        pattern: pattern.try_into()?,
                        options: options.try_into()?,
                    }));
                }
                _ => {}
            }
        }
        Err(self.error())
    }

    fn number(&mut self) -> Result<Bson> {
        let i = self
            .rest
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
            .unwrap_or(self.rest.len());
        let (raw, rest) = self.rest.split_at(i);
        self.rest = rest;
        if raw.contains(['.', 'E', 'e']) {
            let n: f64 = raw.parse().map_err(|_| self.error())?;
            ensure!(n.is_finite(), self.error());
            Ok(Bson::Double(n))
        } else {
            let n: i64 = raw.parse().map_err(|_| self.error())?;
            Ok(i32::try_from(n).map_or(Bson::Int64(n), Bson::Int32))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Bson> {
        ensure!(depth <= 64, self.error());
        self.space()?;
        match self.rest.chars().next().ok_or_else(|| self.error())? {
            '{' => {
                let d = self.object(depth)?;
                if d.len() == 1
                    && d.keys().next().is_some_and(|k| {
                        matches!(
                            k.as_str(),
                            "$oid"
                                | "$date"
                                | "$numberLong"
                                | "$numberInt"
                                | "$numberDouble"
                                | "$numberDecimal"
                                | "$binary"
                                | "$regularExpression"
                                | "$timestamp"
                                | "$minKey"
                                | "$maxKey"
                                | "$uuid"
                        )
                    })
                {
                    return Bson::try_from(Bson::Document(d).into_relaxed_extjson())
                        .map_err(|_| self.error());
                }
                Ok(Bson::Document(d))
            }
            '[' => {
                self.rest = &self.rest[1..];
                Ok(Bson::Array(self.list(']', depth)?))
            }
            '\'' | '"' => Ok(Bson::String(self.string()?)),
            '/' => self.regex(),
            '-' | '0'..='9' => self.number(),
            _ => {
                let mut name = self.word()?;
                match name {
                    "null" => return Ok(Bson::Null),
                    "true" | "false" => return Ok(Bson::Boolean(name == "true")),
                    "new" => name = self.word()?,
                    _ => {}
                }
                let args = self.args(depth)?;
                let text = || match args.as_slice() {
                    [Bson::String(s)] => Ok(s.clone()),
                    [Bson::Int32(n)] => Ok(n.to_string()),
                    [Bson::Int64(n)] => Ok(n.to_string()),
                    _ => Err(self.error()),
                };
                match (name,args.as_slice()){
                    ("ObjectId",[])=>Ok(Bson::ObjectId(ObjectId::new())),
                    ("ObjectId",[Bson::String(s)])=>Ok(Bson::ObjectId(ObjectId::parse_str(s).map_err(|_|self.error())?)),
                    ("ISODate"|"Date",[])=>Ok(Bson::DateTime(DateTime::now())),
                    ("ISODate"|"Date",[Bson::String(s)])=>Ok(Bson::DateTime(DateTime::parse_rfc3339_str(s).map_err(|_|self.error())?)),
                    ("Date",[_])=>Ok(Bson::DateTime(DateTime::from_millis(text()?.parse().map_err(|_|self.error())?))),
                    ("NumberInt",[_])=>Ok(Bson::Int32(text()?.parse().map_err(|_|self.error())?)),
                    ("NumberLong",[_])=>Ok(Bson::Int64(text()?.parse().map_err(|_|self.error())?)),
                    ("NumberDecimal",[_])=>Ok(Bson::Decimal128(text()?.parse::<Decimal128>().map_err(|_|self.error())?)),
                    ("BinData",[Bson::Int32(n),Bson::String(bytes)]) if (0..256).contains(n)=>
                        Bson::try_from(serde_json::json!({"$binary":{"base64":bytes,"subType":format!("{n:02x}")}})).map_err(|_|self.error()),
                    ("UUID",[Bson::String(s)])=>Ok(Bson::Binary(bson::Binary{subtype:bson::spec::BinarySubtype::Uuid,bytes:uuid::Uuid::parse_str(s).map_err(|_|self.error())?.into_bytes().to_vec()})),
                    _=>Err(self.error())
                }
            }
        }
    }
}

pub(super) fn scalar(text: &str) -> Result<Bson> {
    let mut p = Parser {
        rest: text,
        len: text.len(),
    };
    let value = p.value(0)?;
    p.space()?;
    ensure!(p.rest.is_empty(), p.error());
    Ok(value)
}

fn document(b: Bson) -> Result<Document> {
    if let Bson::Document(d) = b {
        Ok(d)
    } else {
        bail!(tr::mongo_args())
    }
}
fn as_string(b: Bson) -> Result<String> {
    if let Bson::String(s) = b {
        Ok(s)
    } else {
        bail!(tr::mongo_args())
    }
}
fn merge(to: &mut Document, extra: Document) -> Result<()> {
    for (name, value) in extra {
        ensure!(!to.contains_key(&name), tr::mongo_args());
        to.insert(name, value);
    }
    Ok(())
}
fn integer(value: &Bson) -> Result<i64> {
    match value {
        Bson::Int32(n) => Ok((*n).into()),
        Bson::Int64(n) => Ok(*n),
        _ => bail!(tr::mongo_args()),
    }
}
fn explain(command: Document, args: Vec<Bson>) -> Result<Document> {
    let mut outer = doc! {"explain":command};
    match args.as_slice() {
        [] => {}
        [Bson::String(level)] => {
            outer.insert("verbosity", level);
        }
        _ => bail!(tr::mongo_args()),
    }
    Ok(outer)
}

impl Parser<'_> {
    fn collection(&mut self, coll: String, method: &str) -> Result<Document> {
        ensure!(!coll.is_empty() && !coll.contains('\0'), tr::mongo_args());
        let mut args = self.args(0)?.into_iter();
        let take = |it: &mut std::vec::IntoIter<Bson>| it.next().context(tr::mongo_args());
        let mut command = match method {
            "find" | "findOne" => {
                let filter = args.next().map(document).transpose()?.unwrap_or_default();
                let mut cmd = doc! {"find":&coll,"filter":filter};
                if let Some(projection) = args.next() {
                    cmd.insert("projection", document(projection)?);
                }
                if method == "findOne" {
                    cmd.insert("limit", 1);
                    cmd.insert("singleBatch", true);
                }
                cmd
            }
            "aggregate" => {
                let pipeline = take(&mut args)?;
                ensure!(matches!(pipeline, Bson::Array(_)), tr::mongo_args());
                doc! {"aggregate":&coll,"pipeline":pipeline,"cursor":{}}
            }
            "countDocuments" | "count" | "estimatedDocumentCount" => {
                let query = if method == "estimatedDocumentCount" {
                    Document::new()
                } else {
                    args.next().map(document).transpose()?.unwrap_or_default()
                };
                if method == "countDocuments" {
                    let mut pipeline = vec![doc! {"$match":query}];
                    let mut options = args.next().map(document).transpose()?.unwrap_or_default();
                    for key in ["skip", "limit"] {
                        if let Some(value) = options.remove(key) {
                            let mut stage = Document::new();
                            stage.insert(format!("${key}"), integer(&value)?);
                            pipeline.push(stage);
                        }
                    }
                    // A plain $count stage returns no row for an empty match.
                    pipeline.push(doc! {"$facet":{"counts":[{"$count":"n"}]}});
                    pipeline.push(doc! {"$project":{"count":{"$ifNull":[{"$arrayElemAt":["$counts.n",0]},0]}}});
                    let mut cmd = doc! {"aggregate":&coll,"pipeline":pipeline,"cursor":{}};
                    merge(&mut cmd, options)?;
                    cmd
                } else {
                    doc! {"count":&coll,"query":query}
                }
            }
            "distinct" => {
                let key = as_string(take(&mut args)?)?;
                let query = args.next().map(document).transpose()?.unwrap_or_default();
                doc! {"distinct":&coll,"key":key,"query":query}
            }
            "getIndexes" => doc! {"listIndexes":&coll,"cursor":{}},
            "stats" => doc! {"collStats":&coll},
            "insertOne" | "insertMany" => {
                let value = take(&mut args)?;
                let docs = match (method, value) {
                    ("insertOne", Bson::Document(d)) => vec![Bson::Document(d)],
                    ("insertMany", Bson::Array(docs))
                        if !docs.is_empty()
                            && docs.iter().all(|d| matches!(d, Bson::Document(_))) =>
                    {
                        docs
                    }
                    _ => bail!(tr::mongo_args()),
                };
                doc! {"insert":&coll,"documents":docs}
            }
            "updateOne" | "updateMany" | "replaceOne" | "deleteOne" | "deleteMany" => {
                let filter = document(take(&mut args)?)?;
                let delete = method.starts_with("delete");
                let mut item = doc! {"q":filter};
                if delete {
                    item.insert("limit", i32::from(method == "deleteOne"));
                } else {
                    let update = take(&mut args)?;
                    ensure!(
                        match (&update, method) {
                            (Bson::Document(d), "replaceOne") =>
                                d.keys().all(|s| !s.starts_with('$')),
                            (Bson::Document(d), _) =>
                                !d.is_empty() && d.keys().all(|s| s.starts_with('$')),
                            (Bson::Array(_), m) => m != "replaceOne",
                            _ => false,
                        },
                        tr::mongo_args()
                    );
                    item.insert("u", update);
                    item.insert("multi", method == "updateMany");
                }
                let mut options = args.next().map(document).transpose()?.unwrap_or_default();
                for key in ["upsert", "collation", "hint", "arrayFilters", "sort"] {
                    if let Some(value) = options.remove(key) {
                        item.insert(key, value);
                    }
                }
                let mut cmd = if delete {
                    doc! {"delete":&coll,"deletes":[item]}
                } else {
                    doc! {"update":&coll,"updates":[item]}
                };
                merge(&mut cmd, options)?;
                cmd
            }
            "createIndex" => {
                let key = document(take(&mut args)?)?;
                ensure!(!key.is_empty(), tr::mongo_args());
                let mut spec = args.next().map(document).transpose()?.unwrap_or_default();
                if !spec.contains_key("name") {
                    let name = key
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "{k}_{}",
                                v.as_str()
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| v.to_string())
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("_");
                    spec.insert("name", name);
                }
                ensure!(!spec.contains_key("key"), tr::mongo_args());
                spec.insert("key", key);
                doc! {"createIndexes":&coll,"indexes":[spec]}
            }
            "dropIndex" => doc! {"dropIndexes":&coll,"index":take(&mut args)?},
            "drop" => doc! {"drop":&coll},
            _ => bail!(tr::mongo_method()),
        };
        if let Some(extra) = args.next() {
            ensure!(
                matches!(
                    method,
                    "find"
                        | "findOne"
                        | "aggregate"
                        | "distinct"
                        | "insertOne"
                        | "insertMany"
                        | "count"
                        | "estimatedDocumentCount"
                ),
                tr::mongo_args()
            );
            merge(&mut command, document(extra)?)?;
        }
        ensure!(args.next().is_none(), tr::mongo_args());

        while self.take('.')? {
            let suffix = self.word()?;
            let args = self.args(0)?;
            ensure!(
                matches!(method, "find" | "aggregate") && !command.contains_key("explain"),
                tr::mongo_method()
            );
            if suffix == "explain" {
                command = explain(command, args)?;
                continue;
            }
            if matches!(suffix, "pretty" | "toArray") && args.is_empty() {
                continue;
            }
            ensure!(args.len() == 1, tr::mongo_args());
            let value = args.into_iter().next().unwrap();
            let key = match suffix {
                "project" if method == "find" => "projection",
                "sort" if method == "find" => "sort",
                "skip" | "limit" if method == "find" => {
                    ensure!(integer(&value)? >= 0, tr::mongo_args());
                    suffix
                }
                "batchSize" if method == "aggregate" => {
                    command.insert("cursor", doc! {"batchSize":integer(&value)?});
                    continue;
                }
                "hint" | "maxTimeMS" | "comment" | "collation" | "allowDiskUse" | "batchSize" => {
                    suffix
                }
                _ => bail!(tr::mongo_method()),
            };
            command.insert(key, value);
        }
        Ok(command)
    }

    fn action(&mut self) -> Result<Action> {
        self.space()?;
        if self.rest.starts_with('{') {
            return Ok(Action::Command {
                database: None,
                command: self.object(0)?,
            });
        }
        let root = self.word()?;
        if root.eq_ignore_ascii_case("use") {
            return Ok(Action::Use(self.key()?));
        }
        if root == "session" {
            self.expect('.')?;
            let method = self.word()?;
            ensure!(self.args(0)?.is_empty(), tr::mongo_args());
            return match method {
                "startTransaction" => Ok(Action::Start),
                "commitTransaction" => Ok(Action::Commit),
                "abortTransaction" => Ok(Action::Abort),
                _ => bail!(tr::mongo_method()),
            };
        }
        ensure!(root == "db", self.error());
        self.space()?;
        if !self.rest.starts_with('[') && !self.take('.')? {
            return Ok(Action::Name);
        }
        self.space()?;
        let mut database = None;
        if self.rest.starts_with('[') {
            self.expect('[')?;
            let coll = self.string()?;
            self.expect(']')?;
            self.expect('.')?;
            let method = self.word()?;
            return Ok(Action::Command {
                database,
                command: self.collection(coll, method)?,
            });
        }
        let mut name = self.word()?;
        self.space()?;
        if name == "getSiblingDB" && self.rest.starts_with('(') {
            self.expect('(')?;
            database = Some(self.string()?);
            self.expect(')')?;
            self.expect('.')?;
            name = self.word()?;
            self.space()?;
        }
        let command = if self.rest.starts_with('(') && name != "getCollection" {
            let mut args = self.args(0)?.into_iter();
            let cmd = match name {
                "getName" if database.is_none() => {
                    ensure!(args.len() == 0, tr::mongo_args());
                    return Ok(Action::Name);
                }
                "runCommand" => document(args.next().context(tr::mongo_args())?)?,
                "getCollectionNames" | "getCollectionInfos" => {
                    let mut cmd = doc! {"listCollections":1,"cursor":{}};
                    if name == "getCollectionNames" {
                        cmd.insert("nameOnly", true);
                        cmd.insert("authorizedCollections", true);
                    }
                    if let Some(filter) = args.next() {
                        cmd.insert("filter", document(filter)?);
                    }
                    cmd
                }
                "stats" => doc! {"dbStats":1},
                "version" => doc! {"buildInfo":1},
                "createCollection" => {
                    let mut cmd =
                        doc! {"create":as_string(args.next().context(tr::mongo_args())?)?};
                    if let Some(opts) = args.next() {
                        merge(&mut cmd, document(opts)?)?;
                    }
                    cmd
                }
                "dropDatabase" => doc! {"dropDatabase":1},
                _ => bail!(tr::mongo_method()),
            };
            ensure!(args.next().is_none(), tr::mongo_args());
            cmd
        } else {
            let collection = if name == "getCollection" && self.rest.starts_with('(') {
                self.expect('(')?;
                let c = self.string()?;
                self.expect(')')?;
                c
            } else {
                name.to_string()
            };
            self.expect('.')?;
            let method = self.word()?;
            if method == "explain" {
                let args = self.args(0)?;
                self.expect('.')?;
                let method = self.word()?;
                ensure!(
                    matches!(method, "find" | "aggregate" | "count"),
                    tr::mongo_method()
                );
                explain(self.collection(collection, method)?, args)?
            } else {
                self.collection(collection, method)?
            }
        };
        Ok(Action::Command { database, command })
    }
}

pub(super) fn parse(text: &str) -> Result<Action> {
    let mut p = Parser {
        rest: text,
        len: text.len(),
    };
    let result = p.action()?;
    p.take(';')?;
    p.space()?;
    ensure!(p.rest.is_empty(), p.error());
    if let Action::Command { command, .. } = &result {
        ensure!(!command.is_empty(), tr::mongo_args());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cmd(text: &str) -> Document {
        let Action::Command { command, .. } = parse(text).unwrap() else {
            panic!("expected a database command")
        };
        command
    }
    #[test]
    fn field_order_nested_objects_and_bson_types() {
        let command = cmd(
            r#"db.getCollection('order.items').find({n:{$gte:NumberLong('9007199254740993')}, owner:ObjectId('64eb3510d3084796a8c14122'), msg:"a;b",when:ISODate("2025-01-02T00:00:00Z")},{name:1}).sort({z:1,a:-1}).skip(3).limit(10);"#,
        );
        assert_eq!(command.keys().next().unwrap(), "find");
        assert_eq!(command.get_str("find").unwrap(), "order.items");
        let filter = command.get_document("filter").unwrap();
        assert_eq!(
            filter.get_document("n").unwrap().get_i64("$gte").unwrap(),
            9007199254740993
        );
        assert_eq!(filter.get_str("msg").unwrap(), "a;b");
        assert!(filter.get_object_id("owner").is_ok());
        assert!(filter.get_datetime("when").is_ok());
        assert_eq!(
            command.get_document("sort").unwrap().keys().next().unwrap(),
            "z"
        );
        assert_eq!(command.get_i32("skip").unwrap(), 3);
        assert_eq!(command.get_i32("limit").unwrap(), 10);
        let raw = cmd(
            r#"{"find":"users","filter":{"_id":{"$oid":"64eb3510d3084796a8c14122"},"d":{"$numberDecimal":"123.45"}}}"#,
        );
        assert_eq!(raw.keys().next().unwrap(), "find");
        assert!(
            raw.get_document("filter")
                .unwrap()
                .get_object_id("_id")
                .is_ok()
        );
        assert!(matches!(
            raw.get_document("filter").unwrap().get("d"),
            Some(Bson::Decimal128(_))
        ));
        let regex = cmd(r"db.products.find({name:/^a\/b/i})");
        assert!(matches!(
            regex.get_document("filter").unwrap().get("name"),
            Some(Bson::RegularExpression(_))
        ));
    }
    #[test]
    fn aggregates_updates_and_destructive_operations_are_explicit() {
        let c = cmd("db.items.aggregate([{$match:{ok:true}},{$group:{_id:'$kind',n:{$sum:1}}}])");
        assert_eq!(c.get_array("pipeline").unwrap().len(), 2);
        let c = cmd("db.items.updateMany({ok:false},{$set:{ok:true}},{upsert:false})");
        let update = c.get_array("updates").unwrap()[0].as_document().unwrap();
        assert!(update.get_bool("multi").unwrap());
        assert!(!update.get_bool("upsert").unwrap());
        let c = cmd("db.items.deleteOne({n:1})");
        assert_eq!(
            c.get_array("deletes").unwrap()[0]
                .as_document()
                .unwrap()
                .get_i32("limit")
                .unwrap(),
            1
        );
        assert_eq!(cmd("db.runCommand({ping:1})"), doc! {"ping":1});
        assert_eq!(
            cmd("db['order.items'].findOne()").get_i32("limit").unwrap(),
            1
        );
        assert_eq!(
            cmd("db.items.find().explain('executionStats')")
                .get_str("verbosity")
                .unwrap(),
            "executionStats"
        );
        for bad in [
            "db.users.deleteMany()",
            "db.users.updateOne({},{x:1})",
            "db.users.deleteOne({}, {deletes:[]})",
            "db.users.insertMany([])",
            "db.users.find({a:1,a:2})",
            "db.foo.find();db.foo.drop()",
            "db.users.find({bad:1e+})",
            "db.users.find().forEach(alert)",
            "process.exit(1)",
            "db.users.find({x:eval('test')})",
        ] {
            assert!(parse(bad).is_err(), "accepted {bad}");
        }
        let deep = format!("db.foo.find({{n:{}0{}}})", "[".repeat(128), "]".repeat(128));
        assert!(parse(&deep).is_err());
    }
}
