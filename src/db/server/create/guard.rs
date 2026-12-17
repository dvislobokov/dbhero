//! Validate statement boundaries and the target before opening a write
//! connection. Expressions themselves are validated by the designer.
use super::{Engine, invalid};
use crate::db::create::MySqlDdl;
use anyhow::{Result, ensure};
use sqlparser::{
    dialect::{Dialect, MsSqlDialect},
    parser::Parser,
    tokenizer::{Token, Tokenizer, Whitespace},
};

fn keyword(token: &Token, expected: &str) -> bool {
    matches!(token, Token::Word(w) if w.quote_style.is_none() && w.value.eq_ignore_ascii_case(expected))
}

fn identifier(token: &Token, quote: char) -> Option<&str> {
    match token {
        Token::Word(w) if w.quote_style == Some(quote) && !w.value.is_empty() => Some(&w.value),
        _ => None,
    }
}

fn tokens(sql: &str, dialect: &dyn Dialect) -> Result<Vec<Token>> {
    let mut list = Tokenizer::new(dialect, sql)
        .tokenize()
        .map_err(|_| anyhow::anyhow!(invalid()))?;
    list.retain(|t| {
        !matches!(
            t,
            Token::Whitespace(Whitespace::Space | Whitespace::Tab | Whitespace::Newline)
        )
    });
    ensure!(list.pop() == Some(Token::SemiColon), invalid());
    // Comments count as whitespace in the tokenizer. Reject them as well as
    // extra terminators. MySQL executable comments can contain commands.
    ensure!(
        !list
            .iter()
            .any(|t| matches!(t, Token::Whitespace(_) | Token::SemiColon)),
        invalid()
    );
    Ok(list)
}

// T-SQL also accepts consecutive statements without a semicolon. Locate the
// closing parenthesis, including nested types and CHECK expressions, and only
// allow the clauses emitted after it by each renderer.
fn after_list(tokens: &[Token]) -> Result<&[Token]> {
    let [Token::LParen, rest @ ..] = tokens else {
        anyhow::bail!(invalid());
    };
    let mut depth = 1;
    for (n, token) in rest.iter().enumerate() {
        match token {
            Token::LParen => depth += 1,
            Token::RParen => {
                depth -= 1;
                if depth == 0 {
                    return Ok(&rest[n + 1..]);
                }
            }
            _ => {}
        }
    }
    anyhow::bail!(invalid())
}

fn index_tail(mut tail: &[Token]) -> Result<()> {
    if let [include, rest @ ..] = tail
        && keyword(include, "INCLUDE")
    {
        tail = after_list(rest)?;
    }
    if let [filter, predicate @ ..] = tail {
        ensure!(keyword(filter, "WHERE"), invalid());
        let mut parser = Parser::new(&MsSqlDialect {}).with_tokens(predicate.to_vec());
        parser
            .parse_expr()
            .map_err(|_| anyhow::anyhow!(invalid()))?;
        ensure!(parser.peek_token().token == Token::EOF, invalid());
    }
    Ok(())
}

fn innodb(tokens: &[Token]) -> bool {
    let tail = match tokens {
        [rest @ .., comment, Token::Eq, Token::SingleQuotedString(_)]
            if keyword(comment, "COMMENT") =>
        {
            rest
        }
        rest => rest,
    };
    matches!(tail, [engine, Token::Eq, name] if keyword(engine, "ENGINE") && keyword(name, "InnoDB"))
}

/// Only the SQL Server renderer can produce multiple statements, and only
/// CREATE INDEX on the newly created table may follow the table definition.
/// Return whether CHECK enforcement must be verified before sending the DDL.
pub(super) fn validate(engine: Engine, schema: &str, statements: &[String]) -> Result<bool> {
    let (dialect, quote): (&dyn Dialect, char) = if engine == Engine::Ms {
        (&MsSqlDialect {}, '[')
    } else {
        (&MySqlDdl, '`')
    };
    let (table, indexes) = statements
        .split_first()
        .ok_or_else(|| anyhow::anyhow!(invalid()))?;
    let table = tokens(table, dialect)?;
    let [create, kind, owner, Token::Period, name, body @ ..] = table.as_slice() else {
        anyhow::bail!(invalid());
    };
    ensure!(
        keyword(create, "CREATE")
            && keyword(kind, "TABLE")
            && identifier(owner, quote) == Some(schema)
            && identifier(name, quote).is_some(),
        invalid()
    );
    let tail = after_list(body)?;
    if engine != Engine::Ms {
        ensure!(indexes.is_empty() && innodb(tail), invalid());
        return Ok(table.iter().any(|t| keyword(t, "CHECK")));
    }
    ensure!(tail.is_empty(), invalid());
    for sql in indexes {
        let index = tokens(sql, dialect)?;
        let rest = match index.as_slice() {
            [first, unique, rest @ ..] if keyword(first, "CREATE") && keyword(unique, "UNIQUE") => {
                rest
            }
            [first, rest @ ..] if keyword(first, "CREATE") => rest,
            _ => anyhow::bail!(invalid()),
        };
        let [
            kind,
            index_name,
            on,
            target_owner,
            Token::Period,
            target,
            fields @ ..,
        ] = rest
        else {
            anyhow::bail!(invalid());
        };
        ensure!(
            keyword(kind, "INDEX")
                && identifier(index_name, quote).is_some()
                && keyword(on, "ON")
                && target_owner == owner
                && target == name,
            invalid()
        );
        index_tail(after_list(fields)?)?;
    }
    Ok(false)
}
