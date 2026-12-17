use super::{Options, Source};
use crate::i18n as tr;
use anyhow::{Context, Result, ensure};
use rusqlite::TransactionBehavior;
use std::{io::ErrorKind, path::Path};

/// Initialize the header next to the destination and never replace an existing
/// file, including one created between the save dialog and the filesystem call.
pub(crate) fn new_file(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(!path.try_exists()?, tr::sqlite_file_exists());
    let file = tempfile::Builder::new()
        .prefix(".dbhero-")
        .suffix(".sqlite")
        .tempfile_in(parent)?;
    let source = Source::File(file.path().to_owned());
    {
        let conn = source.sqlite_for_write()?;
        // Opening an empty SQLite file alone does not write its database header.
        conn.execute_batch("VACUUM")?;
    }
    if let Err(e) = file.persist_noclobber(path) {
        if e.error.kind() == ErrorKind::AlreadyExists {
            anyhow::bail!(tr::sqlite_file_exists());
        }
        return Err(e.error.into());
    }
    Ok(())
}

pub(super) fn options(source: &Source) -> Result<Options> {
    let can_create = match source.sqlite_for_write() {
        Ok(_) => true,
        Err(_) => {
            // Still allow a SQL preview if this is a readable, read-only file.
            source.sqlite()?;
            false
        }
    };
    Ok(Options {
        can_create,
        types: [
            "INTEGER",
            "TEXT",
            "REAL",
            "BLOB",
            "INT",
            "ANY",
            "NUMERIC",
            "BOOLEAN",
            "DATE",
            "DATETIME",
            "DECIMAL(10,2)",
            "VARCHAR(255)",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        ..Default::default()
    })
}

pub(super) fn apply(source: &Source, statements: &[String]) -> Result<()> {
    let mut conn = source.sqlite_for_write()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (i, statement) in statements.iter().enumerate() {
        tx.execute(statement, [])
            .with_context(|| tr::ddl_step(i + 1))?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::create::{Column, Design, Index, Key},
        editor::Dialect,
    };

    fn example(name: &str) -> Design {
        Design {
            dialect: Dialect::Sqlite,
            schema: "main".into(),
            name: name.into(),
            strict: true,
            columns: vec![
                Column {
                    name: "id".into(),
                    data_type: "INTEGER".into(),
                    identity: "AUTOINCREMENT".into(),
                    ..Default::default()
                },
                Column {
                    name: "label".into(),
                    data_type: "TEXT".into(),
                    not_null: true,
                    default: "'new'".into(),
                    ..Default::default()
                },
            ],
            keys: vec![Key {
                primary: true,
                columns: vec!["id".into()],
                ..Default::default()
            }],
            indexes: vec![Index {
                name: "label_idx".into(),
                columns: vec!["label".into()],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn new_file_is_valid_and_never_overwrites_or_recreates_a_database() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("Мой проект.sqlite");
        new_file(&path)?;
        assert!(std::fs::read(&path)?.starts_with(b"SQLite format 3\0"));
        let source = Source::File(path.clone());
        assert!(source.catalog()?.tables.is_empty());
        assert!(Options::load(&source, "main")?.can_create);
        example("team").apply(&source)?;
        assert!(new_file(&path).is_err());
        assert!(source.describe("main", "team")?.transactional);
        assert!(source.query("CREATE TABLE leaked (id INTEGER)").is_err());
        assert_eq!(source.catalog()?.tables.len(), 1);
        std::fs::remove_file(&path)?;
        assert!(example("missing").apply(&source).is_err());
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn demo_ddl_is_local_and_an_index_failure_rolls_back_the_table() -> Result<()> {
        let source = Source::demo();
        let d = example("demo_team");
        assert!(d.sql()?.contains("AUTOINCREMENT"));
        d.apply(&source)?;
        assert!(d.apply(&source).is_err());
        let t = source.describe("main", "demo_team")?;
        assert_eq!(t.primary, ["id"]);
        assert!(t.fields[0].defaulted);
        assert!(source.query("SELECT * FROM demo_team")?.rows.is_empty());
        assert!(Source::demo().query("SELECT * FROM demo_team").is_err());
        assert!(example("must_rollback").apply(&source).is_err());
        assert!(source.query("SELECT * FROM must_rollback").is_err());
        assert!(source.query("SELECT * FROM demo_team").is_ok());
        let mut bad = example("wrong_target");
        bad.dialect = Dialect::Pg;
        assert!(bad.apply(&source).is_err());
        Ok(())
    }
}
