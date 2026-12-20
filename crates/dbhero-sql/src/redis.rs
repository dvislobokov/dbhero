//! Redis command files use one command per line. Quoting is for encoding
//! arguments, never for running a local shell.
use crate::context::{Query, Token};
use anyhow::{Context, Result, bail, ensure};
use dbhero_core::i18n as tr;
use std::ops::Range;

pub fn segments(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut list = Vec::new();
    let (mut quote, mut start, mut comment) = (0u8, None, false);
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if comment {
            if matches!(c, b'\r' | b'\n') {
                comment = false;
            }
        } else if quote != 0 {
            if c == quote {
                quote = 0;
            } else if c == b'\\' {
                i += 1;
            }
        } else if matches!(c, b'\r' | b'\n' | b';') {
            if let Some(from) = start.take() {
                list.push(from..i);
            }
        } else if start.is_none() && c == b'#' {
            comment = true;
        } else if !c.is_ascii_whitespace() {
            if matches!(c, b'\'' | b'"') && (start.is_none() || bytes[i - 1].is_ascii_whitespace())
            {
                quote = c;
            }
            start.get_or_insert(i);
        }
        i += 1;
    }
    if let Some(from) = start {
        list.push(from..text.len());
    }
    list
}

pub fn args(command: &str) -> Result<Vec<Vec<u8>>> {
    let input = command.as_bytes();
    let mut args = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if input[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let mut arg = Vec::new();
        if matches!(input[i], b'\'' | b'"') {
            let delimiter = input[i];
            i += 1;
            loop {
                let b = *input.get(i).context(tr::redis_quote())?;
                i += 1;
                if b == delimiter {
                    break;
                }
                if b != b'\\' {
                    arg.push(b);
                    continue;
                }
                let escaped = *input.get(i).context(tr::redis_quote())?;
                i += 1;
                if delimiter == b'\'' && escaped != delimiter && escaped != b'\\' {
                    arg.extend([b'\\', escaped]);
                    continue;
                }
                arg.push(match escaped {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    b'a' => 7,
                    b'b' => 8,
                    b'x' => {
                        let [a, b] = input.get(i..i + 2).context(tr::redis_hex())? else {
                            unreachable!()
                        };
                        let hex = |c: &u8| (*c as char).to_digit(16).context(tr::redis_hex());
                        i += 2;
                        (hex(a)? * 16 + hex(b)?) as u8
                    }
                    b'\\' | b'"' | b'\'' => escaped,
                    _ => bail!(tr::redis_escape()),
                });
            }
            ensure!(
                i == input.len() || input[i].is_ascii_whitespace(),
                tr::redis_quote()
            );
        } else {
            let from = i;
            while i < input.len() && !input[i].is_ascii_whitespace() {
                i += 1;
            }
            arg.extend_from_slice(&input[from..i]);
        }
        args.push(arg);
    }
    ensure!(
        args.first().is_some_and(|a| !a.is_empty() && a.is_ascii()),
        tr::redis_command()
    );
    Ok(args)
}

// The displayed key is also a single valid argument. Empty, binary and
// control-containing keys can be pasted directly into a Redis console.
pub fn argument(bytes: &[u8]) -> String {
    use std::fmt::Write;
    if let Ok(s) = std::str::from_utf8(bytes)
        && !s.is_empty()
        && !s.starts_with('#')
        && !s.contains([';', '\\', '"', '\''])
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return s.into();
    }
    if let Ok(s) = std::str::from_utf8(bytes)
        && !s.chars().any(char::is_control)
    {
        return serde_json::Value::from(s).to_string();
    }
    let mut text = String::from("\"");
    for &byte in bytes {
        match byte {
            b'"' | b'\\' => {
                text.push('\\');
                text.push(byte as char);
            }
            b'\n' => text.push_str("\\n"),
            b'\r' => text.push_str("\\r"),
            b'\t' => text.push_str("\\t"),
            32..=126 => text.push(byte as char),
            _ => write!(&mut text, "\\x{byte:02x}").unwrap(),
        }
    }
    text.push('"');
    text
}

pub const COMMANDS: &[&str] = &[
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

pub fn at(text: &str, pos: usize, hover: bool) -> Option<Query> {
    let active = segments(text)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_do_not_split_quoted_values_or_run_comments() -> Result<()> {
        let text =
            "# ignored ;\r\n SET a \"рус;\\t\\xff\\x00\"; GET a\r\nECHO 'it\\'s 7'\nSET x \"\"";
        let slices = segments(text);
        assert_eq!(slices.len(), 4);
        let parsed = slices
            .into_iter()
            .map(|r| args(&text[r]))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(parsed[0][2], ["рус".as_bytes(), b";\t\xff\x00"].concat());
        assert_eq!(parsed[1][1], b"a");
        assert_eq!(parsed[2][1], b"it's 7");
        assert_eq!(parsed[3][2], b"");
        assert!(args("GET \"unterminated").is_err());
        assert!(args("ECHO \"\\x0g\"").is_err());
        assert!(args("ECHO 'x'y").is_err());
        Ok(())
    }

    #[test]
    fn server_keys_round_trip_as_one_argument() -> Result<()> {
        for key in [
            Vec::new(),
            (0..=255).collect(),
            b"\"; FLUSHALL\n #".to_vec(),
            b"order:42".to_vec(),
            "стол:7".as_bytes().to_vec(),
            "стол заказов".as_bytes().to_vec(),
        ] {
            let command = format!("GET {}", argument(&key));
            assert_eq!(segments(&command).len(), 1);
            let parsed = args(&command)?;
            assert_eq!(parsed.len(), 2);
            assert_eq!(parsed[1], key);
        }
        Ok(())
    }
}
