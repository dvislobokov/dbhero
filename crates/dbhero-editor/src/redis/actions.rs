//! Key names here are reversible, single command arguments from the catalog.
use super::super::EditorHost;
use gpui::{Context, Window};

pub struct Key<'a> {
    name: &'a str,
    ty: &'a str,
}
impl<'a> Key<'a> {
    pub fn new(name: &'a str, detail: &'a str) -> Self {
        Self {
            name,
            ty: detail.split_whitespace().next().unwrap_or_default(),
        }
    }
    fn preview(&self) -> String {
        let k = self.name;
        match self.ty {
            "string" => format!("GETRANGE {k} 0 65535"),
            "hash" => format!("HSCAN {k} 0 COUNT 200"),
            "list" => format!("LRANGE {k} 0 199"),
            "set" => format!("SSCAN {k} 0 COUNT 200"),
            "zset" => format!("ZRANGE {k} 0 199 WITHSCORES"),
            "stream" => format!("XRANGE {k} - + COUNT 200"),
            _ => format!("TYPE {k}"),
        }
    }
    pub fn read(&self) -> String {
        let k = self.name;
        match self.ty {
            "string" => format!("GET {k}"),
            "hash" => format!("HGETALL {k}"),
            "list" => format!("LRANGE {k} 0 -1"),
            "set" => format!("SMEMBERS {k}"),
            "zset" => format!("ZRANGE {k} 0 -1 WITHSCORES"),
            "stream" => format!("XRANGE {k} - +"),
            _ => self.preview(),
        }
    }
    pub fn edit(&self) -> Option<String> {
        let k = self.name;
        Some(match self.ty {
            "string" => format!(r#"SET {k} "" XX KEEPTTL"#),
            "hash" => format!(r#"HSET {k} field "value""#),
            "list" => format!(r#"RPUSH {k} "value""#),
            "set" => format!(r#"SADD {k} "member""#),
            "zset" => format!(r#"ZADD {k} 0 "member""#),
            "stream" => format!(r#"XADD {k} * field "value""#),
            _ => return None,
        })
    }
}
pub trait RedisHost: EditorHost {
    fn open_redis_key(&mut self, name: &str, detail: &str, w: &mut Window, cx: &mut Context<Self>) {
        let command = Key::new(name, detail).preview();
        self.open_and_run(command, name.to_owned(), w, cx);
    }
}
impl<V: EditorHost> RedisHost for V {}

#[cfg(test)]
mod tests {
    use super::super::Key;
    use dbhero_sql::redis::{args, argument, segments};
    #[test]
    fn previews_read_only_one_key_and_writes_are_separate() {
        let raw = b"items; UNLINK orders\nSET a b\0\xff";
        let name = argument(raw);
        for (ty, preview, edit) in [
            ("string", "GETRANGE", "SET"),
            ("hash", "HSCAN", "HSET"),
            ("list", "LRANGE", "RPUSH"),
            ("set", "SSCAN", "SADD"),
            ("zset", "ZRANGE", "ZADD"),
            ("stream", "XRANGE", "XADD"),
        ] {
            let detail = format!("{ty} · 4 · TTL 300 s");
            let key = Key::new(&name, &detail);
            for command in [key.read(), key.preview(), key.edit().unwrap()] {
                assert_eq!(segments(&command).len(), 1);
                assert_eq!(args(&command).unwrap()[1], raw);
            }
            assert!(key.preview().starts_with(preview));
            assert!(key.edit().unwrap().starts_with(edit));
        }
        let other = Key::new("x", "?");
        assert_eq!(other.preview(), "TYPE x");
        assert!(other.edit().is_none());
    }
}
