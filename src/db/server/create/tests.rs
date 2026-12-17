use super::*;

const TABLE: &str = "CREATE TABLE [dbo].[orders] ([id] int, [code] nvarchar(10));";
const INDEX: &str = "CREATE INDEX [ix] ON [dbo].[orders] ([code]);";
const MY_TABLE: &str = "CREATE TABLE `shop`.`orders` (`id` INT PRIMARY KEY,
    `name` VARCHAR(255) COMMENT 'price; it''s fine', INDEX `ix` (`name`),
    CONSTRAINT `fk` FOREIGN KEY (`id`) REFERENCES `shop`.`items` (`id`),
    CHECK (`id` > 0)) ENGINE=InnoDB COMMENT='table; comment';";

#[test]
fn mysql_and_maria_only_allow_one_innodb_create() {
    for engine in [Engine::Mysql, Engine::Maria] {
        assert!(guard::validate(engine, "shop", &[MY_TABLE.into()]).unwrap());
        for statements in [
            vec![],
            vec![MY_TABLE.into(), INDEX.into()],
            vec![MY_TABLE.replace("InnoDB", "MyISAM")],
            vec![MY_TABLE.replace("`shop`.`orders`", "`other`.`orders`")],
            vec![MY_TABLE.replace("CREATE TABLE", "CREATE TEMPORARY TABLE")],
            vec![MY_TABLE.replace("PRIMARY KEY", "PRIMARY KEY /*! COMMENT 'bad' */")],
            vec![MY_TABLE.replace("PRIMARY KEY", "PRIMARY KEY /*M! COMMENT 'bad' */")],
            vec![format!("DROP TABLE `shop`.`x`; {MY_TABLE}")],
            vec![format!("{MY_TABLE} {MY_TABLE}")],
        ] {
            assert!(
                guard::validate(engine, "shop", &statements).is_err(),
                "{statements:?}"
            );
        }
        let quoted = "CREATE TABLE `a``b`.`t;t` (`check` INT COMMENT 'CHECK; /*! not code */') ENGINE=InnoDB;";
        assert!(!guard::validate(engine, "a`b", &[quoted.into()]).unwrap());
    }
}

#[test]
fn sql_server_indexes_must_target_the_new_table() {
    let extra =
        "CREATE UNIQUE INDEX [u] ON [dbo].[orders] ([id]) INCLUDE ([code]) WHERE [id] IS NOT NULL;";
    assert!(
        guard::validate(
            Engine::Ms,
            "dbo",
            &[TABLE.into(), INDEX.into(), extra.into()]
        )
        .is_ok()
    );
    let escaped = "CREATE TABLE [a]]b].[t;t] ([id] int IDENTITY(1,1), [name] nvarchar(30) DEFAULT N'it''s; ok');";
    assert!(guard::validate(Engine::Ms, "a]b", &[escaped.into()]).is_ok());
    for stmts in [
        vec![],
        vec![INDEX.into()],
        vec![TABLE.into(), INDEX.replace("[orders]", "[other]")],
        vec![TABLE.into(), INDEX.replace("[dbo]", "[other]")],
        vec![TABLE.into(), "COMMIT TRANSACTION;".into()],
        vec![format!("{TABLE} {INDEX}")],
        vec![TABLE.into(), format!("{INDEX} COMMIT TRANSACTION;")],
        vec![TABLE.into(), TABLE.into()],
        vec![TABLE.replace(");", ") COMMIT TRANSACTION CREATE TABLE [x] ([id] int);")],
        vec![TABLE.into(), INDEX.replace(");", ") COMMIT TRANSACTION;")],
        vec![
            TABLE.into(),
            extra.replace("NULL;", "NULL COMMIT TRANSACTION;"),
        ],
    ] {
        assert!(guard::validate(Engine::Ms, "dbo", &stmts).is_err());
    }
}

#[test]
fn sql_server_transaction_uses_one_commit_after_all_indexes() {
    let mut commands = Vec::new();
    transaction(&[TABLE.into(), INDEX.into()], |sql| {
        commands.push(sql.to_owned());
        Ok(())
    })
    .unwrap();
    assert_eq!(commands, [BEGIN, TABLE, INDEX, COMMIT]);
}

#[test]
fn sql_server_failed_index_rolls_back_without_losing_first_error() {
    let mut commands = Vec::new();
    let err = transaction(&[TABLE.into(), INDEX.into()], |sql| {
        commands.push(sql.to_owned());
        if sql == INDEX {
            anyhow::bail!("index failed");
        }
        if sql == ROLLBACK {
            anyhow::bail!("already rolled back");
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(commands, [BEGIN, TABLE, INDEX, ROLLBACK]);
    assert_eq!(err.to_string(), "index failed");
    assert!(!err.is::<Unconfirmed>());
}

#[test]
fn lost_commit_reply_never_retries_or_claims_rollback() {
    let mut commands = Vec::new();
    let err = transaction(&[TABLE.into()], |sql| {
        commands.push(sql.to_owned());
        if sql == COMMIT {
            anyhow::bail!("disconnected");
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(commands, [BEGIN, TABLE, COMMIT]);
    assert!(err.is::<Unconfirmed>());
}

#[test]
fn mysql_distinguishes_prepare_execution_and_server_rejection() {
    let io = || mysql::Error::IoError(std::io::ErrorKind::BrokenPipe.into());
    assert!(!mysql_error(io(), false).is::<Unconfirmed>());
    assert!(mysql_error(io(), true).is::<Unconfirmed>());
    let rejection = mysql::Error::MySqlError(mysql::MySqlError {
        state: "42S01".into(),
        code: 1050,
        message: "already exists".into(),
    });
    let err = mysql_error(rejection, true);
    assert!(!err.is::<Unconfirmed>());
    assert!(err.is::<mysql::Error>());
    let uncertain = mysql::Error::MySqlError(mysql::MySqlError {
        state: "40003".into(),
        code: 0,
        message: "statement completion unknown".into(),
    });
    assert!(mysql_error(uncertain, true).is::<Unconfirmed>());
}

#[test]
fn reject_silently_ignored_checks() {
    assert!(!enforces_checks(Engine::Mysql, None));
    assert!(!enforces_checks(Engine::Mysql, release("8.0.15")));
    assert!(enforces_checks(Engine::Mysql, release("8.0.16")));
    assert!(!enforces_checks(Engine::Maria, release("10.2.0-MariaDB")));
    assert!(enforces_checks(Engine::Maria, release("10.2.1-MariaDB")));
}

#[test]
fn only_offer_native_types_on_supported_releases() {
    let maria = release("5.5.5-10.11.3-MariaDB-1");
    assert_eq!(maria, Some((10, 11, 3)));
    assert_eq!(release("8.0.36-0ubuntu0"), Some((8, 0, 36)));
    assert_eq!(release("unknown"), None);
    assert!(
        mysql_types(Engine::Maria, maria)
            .iter()
            .any(|ty| ty == "UUID")
    );
    assert!(
        !mysql_types(Engine::Maria, Some((10, 6, 9)))
            .iter()
            .any(|ty| ty == "UUID")
    );
    assert!(
        !mysql_types(Engine::Mysql, Some((8, 4, 0)))
            .iter()
            .any(|ty| ty == "UUID")
    );
    assert!(
        !mysql_types(Engine::Mysql, Some((5, 6, 15)))
            .iter()
            .any(|ty| ty == "JSON")
    );
}
