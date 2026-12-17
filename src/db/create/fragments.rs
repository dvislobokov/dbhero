//! Free-form fields are individually parsed as PostgreSQL fragments. They
//! never supply identifiers, clauses or commands outside their assigned slot.
use super::{Design, msg};
use anyhow::{Result, bail, ensure};
use sqlparser::{
    ast::{Expr, FunctionArg, FunctionArgExpr, FunctionArguments, InTarget},
    dialect::PostgreSqlDialect,
    parser::Parser,
    tokenizer::{Token, Tokenizer, Whitespace},
};
use std::collections::HashSet;

fn parser(input: &str, is_type: bool) -> Result<Parser<'static>> {
    let invalid = if is_type {
        msg::type_name()
    } else {
        msg::expression()
    };
    let dialect = &PostgreSqlDialect {};
    ensure!(
        !input.is_empty() && input.len() <= 16_384 && !input.contains('\0'),
        invalid
    );
    let mut tokens = Tokenizer::new(dialect, input)
        .tokenize()
        .map_err(|_| anyhow::anyhow!(invalid))?;
    tokens.retain(|t| {
        !matches!(
            t,
            Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab)
        )
    });
    // Keep the live editor and recursive parser bounded even while pasting.
    ensure!(!tokens.is_empty() && tokens.len() <= 512, invalid);
    let mut closers = Vec::new();
    for token in &tokens {
        match token {
            Token::LParen => closers.push(Token::RParen),
            Token::LBracket => closers.push(Token::RBracket),
            Token::RParen | Token::RBracket => {
                ensure!(closers.pop().as_ref() == Some(token), invalid)
            }
            Token::Word(w) => ensure!(
                matches!(w.quote_style, None | Some('"')) && w.value.len() <= 63,
                invalid
            ),
            Token::Comma | Token::Period | Token::Number(..) | Token::Minus => {}
            Token::SingleQuotedString(_)
            | Token::DoubleColon
            | Token::Plus
            | Token::Mul
            | Token::Div
            | Token::Mod
            | Token::Eq
            | Token::Neq
            | Token::Lt
            | Token::Gt
            | Token::LtEq
            | Token::GtEq
            | Token::StringConcat
            | Token::Ampersand
            | Token::Pipe
            | Token::Caret
            | Token::Tilde
            | Token::TildeAsterisk
            | Token::ExclamationMarkTilde
            | Token::ExclamationMarkTildeAsterisk
            | Token::Arrow
            | Token::LongArrow
            | Token::HashArrow
            | Token::HashLongArrow
            | Token::AtArrow
            | Token::ArrowAt
            | Token::Question
            | Token::Overlap
                if !is_type => {}
            // Includes semicolons, comments, dollar quoting and placeholders.
            _ => bail!(invalid),
        }
        ensure!(closers.len() <= 24, invalid);
    }
    ensure!(closers.is_empty(), invalid);
    Ok(Parser::new(dialect)
        .with_recursion_limit(48)
        .with_tokens(tokens))
}

pub(super) fn data_type(input: &str) -> Result<&str> {
    let input = input.trim();
    let mut p = parser(input, true)?;
    ensure!(
        p.parse_data_type().is_ok() && p.peek_token().token == Token::EOF,
        msg::type_name()
    );
    Ok(input)
}

pub(super) fn expression(input: &str) -> Result<&str> {
    let input = input.trim();
    let mut p = parser(input, false)?;
    let expr = p
        .parse_expr()
        .map_err(|_| anyhow::anyhow!(msg::expression()))?;
    ensure!(p.peek_token().token == Token::EOF, msg::expression());
    scalar(&expr)?;
    Ok(input)
}

// Permit scalar expressions and commonly used built-ins, but never execute
// subqueries, aggregate/window expressions or arbitrary stored routines.
fn scalar(expr: &Expr) -> Result<()> {
    scalar_for(expr, |name| {
        let short = name.strip_prefix("pg_catalog.").unwrap_or(name);
        matches!(
            short,
            "now"
                | "current_date"
                | "current_time"
                | "current_timestamp"
                | "localtime"
                | "localtimestamp"
                | "transaction_timestamp"
                | "statement_timestamp"
                | "clock_timestamp"
                | "current_user"
                | "session_user"
                | "gen_random_uuid"
                | "uuidv4"
                | "uuidv7"
                | "random"
                | "coalesce"
                | "nullif"
                | "greatest"
                | "least"
                | "abs"
                | "round"
                | "trunc"
                | "ceil"
                | "ceiling"
                | "floor"
                | "mod"
                | "power"
                | "sqrt"
                | "sign"
                | "upper"
                | "lower"
                | "length"
                | "char_length"
                | "character_length"
                | "octet_length"
                | "initcap"
                | "btrim"
                | "ltrim"
                | "rtrim"
                | "left"
                | "right"
                | "concat"
                | "concat_ws"
                | "substr"
                | "replace"
                | "split_part"
                | "regexp_replace"
                | "regexp_like"
                | "reverse"
                | "md5"
                | "encode"
                | "decode"
                | "date_part"
                | "date_trunc"
                | "make_date"
                | "make_time"
                | "make_timestamp"
                | "timezone"
                | "to_char"
                | "to_date"
                | "to_timestamp"
                | "json_build_object"
                | "jsonb_build_object"
                | "jsonb_build_array"
                | "json_build_array"
                | "to_jsonb"
                | "jsonb_typeof"
                | "json_typeof"
                | "jsonb_array_length"
                | "array_length"
                | "cardinality"
                | "array_to_string"
        )
    })
}

pub(super) fn scalar_for(expr: &Expr, allowed: fn(&str) -> bool) -> Result<()> {
    use Expr::*;
    let scalar = |expr: &Expr| scalar_for(expr, allowed);
    let all = |args: &[Expr]| args.iter().try_for_each(scalar);
    match expr {
        Identifier(_) | Value(_) | TypedString(_) => Ok(()),
        Nested(v)
        | IsFalse(v)
        | IsNotFalse(v)
        | IsTrue(v)
        | IsNotTrue(v)
        | IsNull(v)
        | IsNotNull(v)
        | IsUnknown(v)
        | IsNotUnknown(v)
        | UnaryOp { expr: v, .. }
        | Extract { expr: v, .. }
        | Ceil { expr: v, .. }
        | Floor { expr: v, .. }
        | Cast { expr: v, .. }
        | Collate { expr: v, .. } => scalar(v),
        BinaryOp {
            left: a, right: b, ..
        }
        | IsDistinctFrom(a, b)
        | IsNotDistinctFrom(a, b)
        | AnyOp {
            left: a, right: b, ..
        }
        | AllOp {
            left: a, right: b, ..
        }
        | AtTimeZone {
            timestamp: a,
            time_zone: b,
        }
        | Position { expr: a, r#in: b } => {
            scalar(a)?;
            scalar(b)
        }
        Between {
            expr, low, high, ..
        } => {
            scalar(expr)?;
            scalar(low)?;
            scalar(high)
        }
        In {
            expr,
            target: InTarget::List(list),
            ..
        } => {
            scalar(expr)?;
            all(list)
        }
        Like {
            expr,
            pattern,
            escape_char,
            ..
        }
        | ILike {
            expr,
            pattern,
            escape_char,
            ..
        }
        | SimilarTo {
            expr,
            pattern,
            escape_char,
            ..
        } => {
            scalar(expr)?;
            scalar(pattern)?;
            if let Some(escape) = escape_char {
                scalar(escape)?
            }
            Ok(())
        }
        Substring {
            expr,
            substring_from,
            substring_for,
            ..
        } => {
            scalar(expr)?;
            for e in [substring_from, substring_for].into_iter().flatten() {
                scalar(e)?
            }
            Ok(())
        }
        Trim {
            expr,
            trim_what,
            trim_characters,
            ..
        } => {
            scalar(expr)?;
            if let Some(e) = trim_what {
                scalar(e)?
            }
            if let Some(v) = trim_characters {
                all(v)?
            }
            Ok(())
        }
        Convert { expr, styles, .. } => {
            scalar(expr)?;
            all(styles)
        }
        Interval(i) => scalar(&i.value),
        Tuple(args) => all(args),
        Array(a) => all(&a.elem),
        Case {
            operand,
            conditions,
            else_result,
            ..
        } => {
            for e in [operand, else_result].into_iter().flatten() {
                scalar(e)?
            }
            for c in conditions {
                scalar(&c.condition)?;
                scalar(&c.result)?
            }
            Ok(())
        }
        Function(f) => {
            let name = f.name.to_string().to_ascii_lowercase();
            ensure!(allowed(&name), msg::function(&name));
            ensure!(
                f.filter.is_none()
                    && f.over.is_none()
                    && f.within_group.is_empty()
                    && matches!(f.parameters, FunctionArguments::None),
                msg::expression()
            );
            match &f.args {
                FunctionArguments::None => Ok(()),
                FunctionArguments::List(args) if args.clauses.is_empty() => {
                    for arg in &args.args {
                        let FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) = arg else {
                            bail!(msg::expression())
                        };
                        scalar(e)?;
                    }
                    Ok(())
                }
                _ => bail!(msg::expression()),
            }
        }
        _ => bail!(msg::expression()),
    }
}

pub(super) fn partition(design: &Design) -> Result<String> {
    let method = design.partition_by.trim().to_ascii_uppercase();
    let input = design.partition_key.trim();
    if method.is_empty() && input.is_empty() {
        return Ok(String::new());
    }
    ensure!(
        matches!(method.as_str(), "RANGE" | "LIST" | "HASH") && !input.is_empty(),
        msg::partition()
    );
    ensure!(
        design.storage.trim().is_empty() && design.access_method.is_empty(),
        msg::partition_storage()
    );
    let mut p = parser(input, false)?;
    let exprs = p
        .parse_comma_separated(|p| p.parse_expr())
        .map_err(|_| anyhow::anyhow!(msg::partition()))?;
    ensure!(
        p.peek_token().token == Token::EOF && !exprs.is_empty(),
        msg::partition()
    );
    ensure!(method != "LIST" || exprs.len() == 1, msg::partition_list());
    let mut parts = Vec::new();
    for expr in &exprs {
        scalar(expr)?;
        let name = if let Expr::Identifier(id) = expr {
            let name = if id.quote_style.is_none() {
                id.value.to_ascii_lowercase()
            } else {
                id.value.clone()
            };
            let Some(col) = design.columns.iter().find(|c| c.name == name) else {
                bail!(msg::unknown_column(name))
            };
            ensure!(col.generated.trim().is_empty(), msg::partition_generated());
            parts.push(crate::db::quote(&name));
            Some(name)
        } else {
            parts.push(format!("({expr})"));
            None
        };
        let unique = design.keys.iter().map(|k| &k.columns).chain(
            design
                .indexes
                .iter()
                .filter(|i| i.unique)
                .map(|i| &i.columns),
        );
        for columns in unique {
            ensure!(
                name.as_ref().is_some_and(|n| columns.contains(n)),
                msg::partition_unique()
            );
        }
    }
    Ok(format!("\nPARTITION BY {method} ({})", parts.join(", ")))
}

pub(super) fn storage(input: &str) -> Result<String> {
    let mut keys = HashSet::new();
    let mut entries = Vec::new();
    for item in input.split(',') {
        let Some((key, value)) = item.split_once('=') else {
            bail!(msg::storage())
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let simple =
            |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        ensure!(
            simple(key.strip_prefix("toast.").unwrap_or(&key)) && keys.insert(key.clone()),
            msg::storage()
        );
        ensure!(
            simple(value) || value.parse::<f64>().is_ok_and(f64::is_finite),
            msg::storage()
        );
        entries.push(format!("{key} = {value}"));
    }
    Ok(format!("\nWITH ({})", entries.join(", ")))
}
