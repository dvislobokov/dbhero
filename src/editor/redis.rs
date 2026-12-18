//! Redis command files use one command per line. Quoting is for encoding
//! arguments, never for running a local shell.
use crate::i18n as tr;
use anyhow::{Context, Result, bail, ensure};
use std::ops::Range;
mod actions;
mod completion;
pub(crate) use actions::Key;
pub(super) use completion::{at, suggest};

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
