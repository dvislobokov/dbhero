use crate::editor::Dialect;
use std::fmt::Write as _;

impl Dialect {
    // Always return a single literal, independent of the server's backslash mode.
    pub fn text_literal(self, value: &str) -> String {
        match self {
            Self::Mysql | Self::Maria => {
                let mut out = String::from("CONVERT(X'");
                for b in value.bytes() {
                    let _ = write!(out, "{b:02x}");
                }
                out.push_str("' USING utf8mb4)");
                out
            }
            Self::Pg => format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''")),
            Self::ClickHouse => format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'")),
            Self::Ms => format!("N'{}'", value.replace('\'', "''")),
            _ => format!("'{}'", value.replace('\'', "''")),
        }
    }
}
