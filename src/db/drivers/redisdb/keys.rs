use super::*;
use std::sync::Mutex;

const PAGE: usize = catalog::PAGE_SIZE;
const MAX_CHECKPOINTS: usize = 64;
const SCAN_COUNT: usize = 256;

// A SCAN reply may be empty before the end or exceed COUNT. Hold only the
// unconsumed portion of a batch, and a bounded set of recent page starts.
#[derive(Clone, Default)]
struct Bookmark {
    cursor: u64,
    started: bool,
    pending: VecDeque<Vec<u8>>,
}
#[derive(Default)]
pub(in crate::db::drivers) struct Cache {
    pages: Mutex<BTreeMap<(String, usize), Bookmark>>,
    visible: Mutex<Vec<String>>,
}
impl Cache {
    pub(in crate::db::drivers) fn loaded(&self) -> Vec<String> {
        self.visible.lock().unwrap().clone()
    }
    fn resume(&self, prefix: &str, offset: usize) -> (usize, Bookmark) {
        let mut pages = self.pages.lock().unwrap();
        if offset == 0 {
            pages.retain(|(pattern, _), _| pattern != prefix);
            return (0, Bookmark::default());
        }
        pages
            .range((prefix.to_owned(), 0)..=(prefix.to_owned(), offset))
            .next_back()
            .map(|((_, at), b)| (*at, b.clone()))
            .unwrap_or_default()
    }

    fn remember(&self, prefix: &str, offset: usize, bookmark: Bookmark) {
        let size = bookmark.pending.iter().map(Vec::len).sum::<usize>();
        if size > 128 * 1024 || bookmark.pending.len() > 2048 {
            return;
        }
        let mut pages = self.pages.lock().unwrap();
        pages.insert((prefix.to_owned(), offset), bookmark);
        while pages.len() > MAX_CHECKPOINTS {
            pages.pop_first();
        }
    }
}

fn pattern(prefix: &str) -> String {
    let mut s = String::new();
    for c in prefix.chars() {
        if "*?[]\\".contains(c) {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('*');
    s
}

fn text(v: &Value) -> Option<&str> {
    match v {
        Value::SimpleString(s) => Some(s),
        Value::BulkString(bytes) => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

impl Client {
    pub(super) fn databases(&mut self, active: u32, cancel: &Cancel) -> Result<Vec<String>> {
        let mut ids = BTreeSet::new();
        // CONFIG GET and INFO are often disallowed by an ACL. Preserve access
        // to the chosen database when discovery is unavailable.
        let config = self.send(redis::cmd("CONFIG").arg("GET").arg("databases"), cancel)?;
        if let Value::Array(values) = config
            && let Some(n) = values
                .get(1)
                .and_then(text)
                .and_then(|s| s.parse::<u32>().ok())
        {
            ids.extend(0..n.min(128));
        }
        let info = self.send(redis::cmd("INFO").arg("keyspace"), cancel)?;
        if let Some(info) = text(&info) {
            for id in info
                .lines()
                .filter_map(|line| {
                    line.strip_prefix("db")?
                        .split_once(':')?
                        .0
                        .parse::<u32>()
                        .ok()
                })
                .take(128)
            {
                ids.insert(id);
            }
        }
        ids.remove(&active);
        Ok(ids.into_iter().map(|i| i.to_string()).collect())
    }

    pub(super) fn keys(
        &self,
        prefix: &str,
        offset: i64,
        cancel: &Cancel,
    ) -> Result<Vec<(String, String)>> {
        let offset = usize::try_from(offset)?;
        let mut socket = self.open(cancel)?;
        let (mut index, mut at) = self.profile.redis.resume(prefix, offset);
        let wildcard = pattern(prefix);
        let work = async {
            let mut keys = Vec::new();
            let mut seen = BTreeSet::new();
            while keys.len() <= PAGE {
                cancel.check()?;
                if at.pending.is_empty() {
                    if at.started && at.cursor == 0 {
                        break;
                    }
                    let (cursor, items): (u64, Vec<Vec<u8>>) = redis::cmd("SCAN")
                        .arg(at.cursor)
                        .arg("MATCH")
                        .arg(&wildcard)
                        .arg("COUNT")
                        .arg(SCAN_COUNT)
                        .query_async(&mut socket)
                        .await?;
                    at.started = true;
                    at.cursor = cursor;
                    at.pending = items.into();
                    continue;
                }
                let key = at.pending.pop_front().unwrap();
                if index < offset {
                    index += 1;
                    continue;
                }
                if !seen.insert(key.clone()) {
                    continue;
                }
                keys.push(key);
                if keys.len() == PAGE {
                    self.profile
                        .redis
                        .remember(prefix, offset + PAGE, at.clone());
                }
            }
            if keys.is_empty() {
                self.profile.redis.visible.lock().unwrap().clear();
                return Ok::<_, anyhow::Error>(Vec::new());
            }
            let mut metadata = redis::pipe();
            for key in &keys {
                metadata
                    .cmd("TYPE")
                    .arg(key.as_slice())
                    .cmd("PTTL")
                    .arg(key.as_slice());
            }
            let details = socket
                .send_packed_commands(&metadata, 0, keys.len() * 2)
                .await?;
            let mut sizes = redis::pipe();
            let mut positions = Vec::new();
            for (i, key) in keys.iter().enumerate() {
                let Some(kind) = details.get(2 * i).and_then(text) else {
                    continue;
                };
                let cmd = match kind {
                    "string" => "STRLEN",
                    "hash" => "HLEN",
                    "list" => "LLEN",
                    "set" => "SCARD",
                    "zset" => "ZCARD",
                    "stream" => "XLEN",
                    _ => continue,
                };
                positions.push(i);
                sizes.cmd(cmd).arg(key.as_slice());
            }
            let mut counts = BTreeMap::new();
            if !positions.is_empty() {
                for (i, value) in positions.iter().copied().zip(
                    socket
                        .send_packed_commands(&sizes, 0, positions.len())
                        .await?,
                ) {
                    if let Value::Int(n) = value {
                        counts.insert(i, n);
                    }
                }
            }
            let rows = keys
                .into_iter()
                .enumerate()
                .map(|(i, raw)| {
                    let kind = details.get(2 * i).and_then(text).unwrap_or("?");
                    let mut detail = kind.to_string();
                    if let Some(n) = counts.get(&i) {
                        detail.push_str(&format!(" · {n}"));
                        if kind == "string" {
                            detail.push_str(" B");
                        }
                    }
                    if let Some(Value::Int(ms)) = details.get(2 * i + 1) {
                        detail.push_str(&match *ms {
                            -2 => format!(" · {}", tr::redis_expired()),
                            -1 => " · TTL ∞".into(),
                            n if n < 1000 => format!(" · TTL {n} ms"),
                            n => format!(" · TTL {} s", n / 1000),
                        });
                    }
                    (syntax::argument(&raw), detail)
                })
                .collect::<Vec<_>>();
            *self.profile.redis.visible.lock().unwrap() = rows
                .iter()
                .take(PAGE)
                .filter(|(k, _)| k.len() <= 1024)
                .map(|(k, _)| k.clone())
                .collect();
            Ok(rows)
        };
        runtime()?.block_on(async {
            tokio::select! {
                biased;
                _=cancel.cancelled()=>bail!(tr::query_cancelled()),
                result=async{
                    if let Some(duration)=self.profile.options.statement_time(){
                        tokio::time::timeout(duration,work).await.context(tr::query_timeout())?
                    } else {work.await}
                }=>result,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_is_a_literal_prefix() {
        assert_eq!(pattern("a*b?[0]\\z"), "a\\*b\\?\\[0\\]\\\\z*");
    }
}
