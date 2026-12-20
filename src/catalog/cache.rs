//! Retain lightweight names for navigation. Only evict reloadable details.
use super::{Branch, Table, VecDeque};
use std::mem::size_of;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum Detail {
    Table(usize),
    Group(Branch),
}

#[derive(Default)]
pub(super) struct Cache {
    recent: VecDeque<(Detail, usize)>,
    bytes: usize,
}

impl Cache {
    pub fn touch(&mut self, key: Detail) {
        if let Some(pos) = self.recent.iter().position(|(k, _)| *k == key)
            && let Some(entry) = self.recent.remove(pos)
        {
            self.recent.push_back(entry);
        }
    }

    pub fn forget(&mut self, key: Detail) {
        if let Some(pos) = self.recent.iter().position(|(k, _)| *k == key)
            && let Some((_, bytes)) = self.recent.remove(pos)
        {
            self.bytes -= bytes;
        }
    }

    pub fn record(&mut self, key: Detail, bytes: usize) {
        self.forget(key);
        self.bytes += bytes;
        self.recent.push_back((key, bytes));
    }

    /// The active document, edits and the object just fetched are a working set.
    /// A single oversized definition must remain readable until the next request.
    pub fn evict(&mut self, protected: impl Fn(Detail) -> bool) -> Vec<Detail> {
        self.trim(MAX_BYTES, MAX_ENTRIES, protected)
    }

    fn trim(
        &mut self,
        budget: usize,
        count: usize,
        protected: impl Fn(Detail) -> bool,
    ) -> Vec<Detail> {
        let mut removed = vec![];
        let len = self.recent.len();
        self.recent.retain(|(key, size)| {
            if (self.bytes > budget || count + removed.len() < len) && !protected(*key) {
                removed.push(*key);
                self.bytes -= size;
                false
            } else {
                true
            }
        });
        removed
    }
}

fn strings(v: &Vec<String>) -> usize {
    v.capacity() * size_of::<String>() + v.iter().map(String::capacity).sum::<usize>()
}
fn pairs(v: &Vec<(String, String)>) -> usize {
    v.capacity() * size_of::<(String, String)>()
        + v.iter()
            .map(|(a, b)| a.capacity() + b.capacity())
            .sum::<usize>()
}

pub(super) fn table_bytes(t: &Table) -> usize {
    t.ddl.capacity()
        + t.comment.capacity()
        + strings(&t.primary)
        + t.groups.capacity() * size_of::<dbhero_engine::Group>()
        + t.groups.iter().map(|g| pairs(&g.items)).sum::<usize>()
        + t.fields.capacity() * size_of::<dbhero_engine::edit::Field>()
        + t.fields
            .iter()
            .map(|f| f.name.capacity() + f.ty.capacity() + f.editor.heap_bytes())
            .sum::<usize>()
        + t.links.capacity() * size_of::<dbhero_engine::Link>()
        + t.links
            .iter()
            .map(|l| {
                l.name.capacity() + l.table.capacity() + l.schema.capacity() + pairs(&l.columns)
            })
            .sum::<usize>()
}

pub(super) fn group_bytes(g: &dbhero_engine::catalog::Entries) -> usize {
    size_of_val(g) + pairs(&g.items) + g.routine_bytes()
}

pub(super) fn unload(t: &mut Table) {
    *t = Table {
        schema: std::mem::take(&mut t.schema),
        name: std::mem::take(&mut t.name),
        relation: t.relation,
        view: t.view,
        ..Default::default()
    };
}

#[cfg(test)]
mod tests {
    use super::{Cache, Detail::Table as Key, Table, table_bytes, unload};

    #[test]
    fn least_recent_details_are_reclaimed_without_invalidating_edits() {
        let mut cache = Cache::default();
        for n in 0..4 {
            cache.record(Key(n), 10);
        }
        cache.touch(Key(0));
        assert_eq!(cache.trim(25, 4, |k| k == Key(1)), [Key(2), Key(3)]);
        assert_eq!(cache.bytes, 20);
        cache.record(Key(0), 100);
        assert_eq!(cache.bytes, 110);
        assert_eq!(cache.trim(200, 1, |_| false), [Key(1)]);
        assert!(cache.trim(4, 1, |k| k == Key(0)).is_empty());
        cache.forget(Key(0));
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn unloading_releases_allocations_and_keeps_navigation_identity() {
        let mut table = Table {
            schema: "app".into(),
            name: "items".into(),
            relation: "Views",
            view: true,
            ddl: "x".repeat(8192),
            comment: "label".into(),
            loaded: true,
            ..Default::default()
        };
        assert!(table_bytes(&table) >= 8192);
        unload(&mut table);
        assert_eq!(table_bytes(&table), 0);
        assert!(!table.loaded && table.view);
        assert_eq!(
            (table.schema.as_str(), table.name.as_str(), table.relation),
            ("app", "items", "Views")
        );
    }
}
