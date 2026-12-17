//! Parse as one scalar expression in the destination dialect. Never concatenate
//! the original input. Rebuild quoted tokens using that dialect's delimiters.
use super::{Dialect, fragments, msg};
use anyhow::{Result, bail, ensure};
use sqlparser::{
    dialect::{Dialect as ParserDialect, MsSqlDialect, MySqlDialect, SQLiteDialect},
    parser::Parser,
    tokenizer::{Token, Tokenizer, Whitespace},
};

pub(super) fn expression(d: Dialect, expr: &str) -> Result<String> {
    let input = expr.trim();
    ensure!(
        !input.is_empty() && input.len() <= 16_384 && !input.contains('\0'),
        msg::expression()
    );
    // Backslash escaping differs under NO_BACKSLASH_ESCAPES. Accept only
    // unambiguous single-quoted strings. Double quotes depend on ANSI_QUOTES.
    ensure!(!d.mysql() || !input.contains('\\'), msg::mysql_literal());
    let dialect: &dyn ParserDialect = match d {
        Dialect::Sqlite => &SQLiteDialect {},
        Dialect::Ms => &MsSqlDialect {},
        _ => &MySqlDialect {},
    };
    let lexer: &dyn ParserDialect = if d.mysql() { &super::MySqlDdl } else { dialect };
    let mut tokens = Tokenizer::new(lexer, input)
        .tokenize()
        .map_err(|_| anyhow::anyhow!(msg::expression()))?;
    let mut depth = 0usize;
    let mut sql = String::new();
    tokens.retain(|t| {
        !matches!(
            t,
            Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab)
        )
    });
    ensure!(!tokens.is_empty() && tokens.len() <= 512, msg::expression());
    for (i, t) in tokens.iter().enumerate() {
        let previous = i.checked_sub(1).map(|p| &tokens[p]);
        let function_call = matches!(t, Token::LParen)
            && matches!(previous, Some(Token::Word(w)) if !matches!(
                w.value.to_ascii_lowercase().as_str(),
                "in" | "between" | "and" | "or" | "not" | "when" | "then" | "else"
            ));
        if i > 0
            && !matches!(t, Token::Comma | Token::RParen)
            && !matches!(previous, Some(Token::LParen))
            && !function_call
        {
            sql.push(' ');
        }
        let piece = match t {
            Token::LParen => {
                depth += 1;
                ensure!(depth <= 24, msg::expression());
                "(".into()
            }
            Token::RParen => {
                ensure!(depth > 0, msg::expression());
                depth -= 1;
                ")".into()
            }
            Token::Word(w) if w.quote_style.is_none() => {
                ensure!(
                    w.value.chars().all(|c| c == '_' || c.is_alphanumeric()),
                    msg::expression()
                );
                w.value.clone()
            }
            Token::Word(w) => {
                let allowed = match d {
                    Dialect::Sqlite => matches!(w.quote_style, Some('"' | '`')),
                    Dialect::Ms => w.quote_style == Some('['),
                    _ => w.quote_style == Some('`'),
                };
                ensure!(allowed, msg::expression());
                super::ident(d, &w.value)?
            }
            Token::SingleQuotedString(v) => format!("'{}'", v.replace('\'', "''")),
            Token::NationalStringLiteral(v) if d == Dialect::Ms => {
                format!("N'{}'", v.replace('\'', "''"))
            }
            Token::HexStringLiteral(v) if v.bytes().all(|b| b.is_ascii_hexdigit()) => {
                if d == Dialect::Ms {
                    format!("0x{v}")
                } else {
                    format!("X'{v}'")
                }
            }
            Token::Number(v, false)
                if v.bytes().all(|c| {
                    c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-')
                }) =>
            {
                v.clone()
            }
            Token::Comma
            | Token::Plus
            | Token::Minus
            | Token::Mul
            | Token::Div
            | Token::Mod
            | Token::Eq
            | Token::Neq
            | Token::Lt
            | Token::Gt
            | Token::LtEq
            | Token::GtEq
            | Token::Ampersand
            | Token::Pipe
            | Token::Caret
            | Token::Tilde => t.to_string(),
            Token::StringConcat if d == Dialect::Sqlite => t.to_string(),
            Token::Arrow | Token::LongArrow if d != Dialect::Ms => t.to_string(),
            // No comments (including executable MySQL comments), placeholders,
            // batch separators, variables, qualified routines or extra commands.
            _ => bail!(msg::expression()),
        };
        sql.push_str(&piece)
    }
    ensure!(depth == 0, msg::expression());
    let mut parser = Parser::new(dialect)
        .with_recursion_limit(48)
        .with_tokens(tokens);
    let parsed = parser
        .parse_expr()
        .map_err(|_| anyhow::anyhow!(msg::expression()))?;
    ensure!(parser.peek_token().token == Token::EOF, msg::expression());
    let allowed: fn(&str) -> bool = match d {
        Dialect::Sqlite => sqlite_fn,
        Dialect::Ms => ms_fn,
        _ => mysql_fn,
    };
    fragments::scalar_for(&parsed, allowed)?;
    Ok(sql)
}

fn common_fn(name: &str) -> bool {
    matches!(
        name,
        "coalesce"
            | "nullif"
            | "lower"
            | "upper"
            | "trim"
            | "ltrim"
            | "rtrim"
            | "replace"
            | "abs"
            | "round"
            | "ceiling"
            | "floor"
            | "power"
            | "sqrt"
            | "sign"
            | "current_timestamp"
            | "concat"
            | "concat_ws"
            | "substring"
    )
}
fn sqlite_fn(name: &str) -> bool {
    common_fn(name)
        || matches!(
            name,
            "current_date"
                | "current_time"
                | "strftime"
                | "date"
                | "time"
                | "datetime"
                | "unixepoch"
                | "julianday"
                | "ifnull"
                | "iif"
                | "length"
                | "substr"
                | "typeof"
                | "min"
                | "max"
                | "instr"
                | "hex"
                | "quote"
                | "zeroblob"
                | "random"
                | "randomblob"
                | "printf"
                | "format"
                | "json"
                | "json_valid"
                | "json_type"
                | "json_extract"
                | "json_array_length"
                | "json_array"
                | "json_object"
        )
}
fn mysql_fn(name: &str) -> bool {
    common_fn(name)
        || matches!(
            name,
            "now"
                | "current_date"
                | "current_time"
                | "localtime"
                | "localtimestamp"
                | "curdate"
                | "curtime"
                | "date"
                | "time"
                | "year"
                | "month"
                | "day"
                | "dayofmonth"
                | "hour"
                | "minute"
                | "second"
                | "date_format"
                | "datediff"
                | "timestampdiff"
                | "utc_timestamp"
                | "rand"
                | "uuid"
                | "uuid_to_bin"
                | "bin_to_uuid"
                | "unhex"
                | "hex"
                | "md5"
                | "sha2"
                | "if"
                | "ifnull"
                | "greatest"
                | "least"
                | "length"
                | "char_length"
                | "character_length"
                | "octet_length"
                | "left"
                | "right"
                | "substr"
                | "instr"
                | "locate"
                | "reverse"
                | "lpad"
                | "rpad"
                | "mod"
                | "ceil"
                | "truncate"
                | "json_valid"
                | "json_type"
                | "json_extract"
                | "json_unquote"
                | "json_length"
                | "json_array"
                | "json_object"
        )
}
fn ms_fn(name: &str) -> bool {
    common_fn(name)
        || matches!(
            name,
            "current_user"
                | "session_user"
                | "getdate"
                | "getutcdate"
                | "sysdatetime"
                | "sysdatetimeoffset"
                | "sysutcdatetime"
                | "newid"
                | "newsequentialid"
                | "year"
                | "month"
                | "day"
                | "datepart"
                | "dateadd"
                | "datediff"
                | "datediff_big"
                | "isnull"
                | "iif"
                | "len"
                | "datalength"
                | "left"
                | "right"
                | "reverse"
                | "charindex"
                | "checksum"
                | "hashbytes"
                | "json_value"
                | "json_query"
                | "isjson"
        )
}
