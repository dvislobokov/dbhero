use super::super::{Index, K, Query, Source, Suggestions, context::Token, tr};

// Signatures describe completion only. Unknown/module commands are sent too.
const COMMANDS: &[&str] = &[
    "GET key",
    "SET key value [NX | XX] [GET] [EX seconds | PX ms | KEEPTTL]",
    "GETDEL key",
    "GETEX key [EX seconds | PX ms | PERSIST]",
    "MGET key [key ...]",
    "MSET key value [key value ...]",
    "MSETNX key value [key value ...]",
    "GETRANGE key start end",
    "SETRANGE key offset value",
    "SETNX key value",
    "SETEX key seconds value",
    "STRLEN key",
    "APPEND key value",
    "INCR key",
    "INCRBY key increment",
    "INCRBYFLOAT key increment",
    "DECR key",
    "DECRBY key decrement",
    "TYPE key",
    "EXISTS key [key ...]",
    "DEL key [key ...]",
    "UNLINK key [key ...]",
    "RENAME key newkey",
    "RENAMENX key newkey",
    "COPY key destination [DB index] [REPLACE]",
    "TTL key",
    "PTTL key",
    "EXPIRE key seconds [NX | XX | GT | LT]",
    "PEXPIRE key milliseconds",
    "EXPIREAT key timestamp",
    "PEXPIREAT key timestamp",
    "PERSIST key",
    "TOUCH key [key ...]",
    "SCAN cursor [MATCH pattern] [COUNT count] [TYPE type]",
    "HGET key field",
    "HMGET key field [field ...]",
    "HGETALL key",
    "HSET key field value [field value ...]",
    "HSETNX key field value",
    "HINCRBY key field increment",
    "HKEYS key",
    "HVALS key",
    "HDEL key field [field ...]",
    "HLEN key",
    "HEXISTS key field",
    "HSCAN key cursor [MATCH pattern] [COUNT count]",
    "LPUSH key element [element ...]",
    "RPUSH key element [element ...]",
    "LPOP key [count]",
    "RPOP key [count]",
    "LLEN key",
    "LINDEX key index",
    "LRANGE key start stop",
    "LSET key index element",
    "LREM key count element",
    "LTRIM key start stop",
    "BLPOP key [key ...] timeout",
    "BRPOP key [key ...] timeout",
    "SADD key member [member ...]",
    "SREM key member [member ...]",
    "SMEMBERS key",
    "SCARD key",
    "SISMEMBER key member",
    "SSCAN key cursor [MATCH pattern] [COUNT count]",
    "SPOP key [count]",
    "ZADD key score member [score member ...]",
    "ZREM key member [member ...]",
    "ZCARD key",
    "ZSCORE key member",
    "ZRANK key member",
    "ZINCRBY key increment member",
    "ZRANGE key start stop [BYSCORE | BYLEX] [REV] [LIMIT offset count] [WITHSCORES]",
    "ZSCAN key cursor [MATCH pattern] [COUNT count]",
    "ZCOUNT key min max",
    "XADD key id field value [field value ...]",
    "XLEN key",
    "XDEL key id [id ...]",
    "XRANGE key start end [COUNT count]",
    "XREVRANGE key end start [COUNT count]",
    "XREAD [COUNT count] [BLOCK ms] STREAMS key [key ...] id [id ...]",
    "XINFO STREAM key",
    "XTRIM key MAXLEN count",
    "MULTI",
    "EXEC",
    "DISCARD",
    "WATCH key [key ...]",
    "UNWATCH",
    "SELECT index",
    "DBSIZE",
    "RANDOMKEY",
    "PING [message]",
    "ECHO message",
    "TIME",
    "INFO [section]",
    "COMMAND INFO command",
    "CLIENT ID",
    "ACL WHOAMI",
    "MEMORY USAGE key",
    "SLOWLOG GET [count]",
    "EVAL script numkeys [key ...] [arg ...]",
    "EVALSHA sha1 numkeys [key ...] [arg ...]",
    "PUBLISH channel message",
    "JSON.GET key [path ...]",
    "JSON.SET key path value [NX | XX]",
];

pub(in crate::editor) fn at(text: &str, pos: usize, hover: bool) -> Option<Query> {
    let active = super::segments(text)
        .into_iter()
        .find(|r| r.start <= pos && pos <= r.end);
    let span = match active {
        Some(span) => span,
        None if text[..pos]
            .rsplit(['\r', '\n', ';'])
            .next()?
            .trim()
            .is_empty() =>
        {
            pos..pos
        }
        None => return None,
    };
    let command = &text[span.clone()];
    let left = &text[span.start..pos];
    // Colons, periods and hyphens belong to the key. Never replace part of
    // a quoted argument or try to parse a payload as a SQL expression.
    let mut before = vec![];
    let offset = if let Some(space) = left.find(|c: char| c.is_ascii_whitespace()) {
        let name = &left[..space];
        let tail = &left[space..];
        let word = tail.trim_ascii_start();
        if word.contains(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        before.push(Token {
            name: name.to_owned(),
            key: name.to_ascii_uppercase(),
            span: span.start..span.start + space,
            depth: 0,
        });
        left.len() - word.len()
    } else {
        0
    };
    let word = command[offset..]
        .split_ascii_whitespace()
        .next()
        .unwrap_or_default();
    if word.starts_with(['\'', '"', '#']) || (hover && word.is_empty()) {
        return None;
    }
    let start = span.start + offset;
    Some(Query {
        prefix: if hover {
            word.to_owned()
        } else {
            text[start..pos].to_owned()
        },
        range: start..start + word.len(),
        before,
        quoted: false,
        qualifier: None,
        bindings: vec![],
        ctes: vec![],
        aliases: vec![],
        nested: false,
        has_paren: false,
    })
}

pub(in crate::editor) fn suggest(
    q: &Query,
    index: &Index,
    database: Option<&str>,
    out: &mut Suggestions,
) {
    let Some(cmd) = q.before.first() else {
        for &usage in COMMANDS {
            let name = usage.split_ascii_whitespace().next().unwrap();
            out.add(name, name.to_owned(), K::FUNCTION, usage, None);
        }
        return;
    };
    if cmd.key == "SELECT" {
        for db in &index.schemas {
            out.add(db, db.clone(), K::MODULE, tr::database(), None);
        }
    } else if COMMANDS.iter().any(|usage| {
        usage.split_once(' ').is_some_and(|(verb, params)| {
            verb == cmd.key && params.split_ascii_whitespace().next() == Some("key")
        })
    }) && let Source::Driver(profile) = &index.source
    {
        for key in profile.visible_keys(database) {
            out.add(&key, key.clone(), K::FIELD, tr::redis_key(), None);
        }
    }
}
