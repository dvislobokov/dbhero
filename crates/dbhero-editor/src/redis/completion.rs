use super::super::{Index, K, Query, Source, Suggestions, tr};
use dbhero_sql::redis::COMMANDS;
pub(crate) fn suggest(q: &Query, index: &Index, database: Option<&str>, out: &mut Suggestions) {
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
