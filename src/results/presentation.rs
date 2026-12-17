//! Display-only options. Editing, filters, copying and exports use the original
//! cells, including all digits, offsets and subsecond precision.
use crate::{
    db::{Cell, Kind, Temporal},
    i18n as tr,
};
use chrono::{DateTime, Local, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct GridOptions {
    pub pager_bottom: bool,
    pub font_size: u8,
    pub monospace: bool,
    pub striped: bool,
    pub row_lines: bool,
    pub column_lines: bool,
    pub nulls: NullStyle,
    pub booleans: BooleanStyle,
    pub preview_chars: usize,
    pub decimal_comma: bool,
    pub grouping: Grouping,
    pub date: DateStyle,
    pub twelve_hour: bool,
    pub zone: TimeZone,
    pub primary_desc: bool,
    pub read_only: bool,
    pub enter: EnterAction,
    pub tab_wrap: bool,
}

impl Default for GridOptions {
    fn default() -> Self {
        Self {
            pager_bottom: false,
            font_size: 13,
            monospace: false,
            striped: false,
            row_lines: true,
            column_lines: true,
            nulls: NullStyle::Sql,
            booleans: BooleanStyle::Literal,
            preview_chars: 160,
            decimal_comma: false,
            grouping: Grouping::None,
            date: DateStyle::Iso,
            twelve_hour: false,
            zone: TimeZone::Source,
            primary_desc: false,
            read_only: false,
            enter: EnterAction::Stay,
            tab_wrap: true,
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NullStyle {
    Sql,
    Angles,
    EmptySet,
    Dash,
}

impl NullStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sql => "NULL",
            Self::Angles => "<null>",
            Self::EmptySet => "∅",
            Self::Dash => "—",
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BooleanStyle {
    Native,
    Literal,
    YesNo,
    Binary,
}

impl BooleanStyle {
    pub fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Native => ("t", "f"),
            Self::Literal => ("true", "false"),
            Self::YesNo => (tr::grid_yes(), tr::grid_no()),
            Self::Binary => ("1", "0"),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Grouping {
    None,
    Space,
    Punctuation,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DateStyle {
    Iso,
    DayFirst,
    MonthFirst,
    YearFirst,
}

impl DateStyle {
    fn pattern(self) -> &'static str {
        match self {
            Self::Iso => "%Y-%m-%d",
            Self::DayFirst => "%d.%m.%Y",
            Self::MonthFirst => "%m/%d/%Y",
            Self::YearFirst => "%Y/%m/%d",
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TimeZone {
    Source,
    Utc,
    Local,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EnterAction {
    Stay,
    NextColumn,
    NextRow,
}

impl GridOptions {
    pub const PREVIEW_SIZES: [usize; 4] = [80, 160, 320, 640];

    pub fn normalized(mut self) -> Self {
        self.font_size = self.font_size.clamp(11, 24);
        if !Self::PREVIEW_SIZES.contains(&self.preview_chars) {
            self.preview_chars = Self::default().preview_chars;
        }
        self
    }

    pub fn row_height(self, compact: bool) -> f32 {
        f32::from(self.font_size).max(13.) + if compact { 11. } else { 18. }
    }

    pub fn display(self, cell: &Cell, temporal: Option<Temporal>) -> String {
        let text = cell.text.as_str();
        if cell.kind == Kind::Null {
            return self.nulls.label().to_owned();
        }
        if text.len() > self.preview_chars
            && let Some((end, _)) = text.char_indices().nth(self.preview_chars)
        {
            return format!("{}…", &text[..end]);
        }
        match cell.kind {
            Kind::Text if text.is_empty() || text == "NULL" || text == self.nulls.label() => {
                format!("\"{text}\"")
            }
            Kind::Text => temporal
                .and_then(|ty| self.temporal(text, ty))
                .unwrap_or_else(|| text.into()),
            Kind::Number if self.decimal_comma || self.grouping != Grouping::None => {
                self.number(text)
            }
            Kind::Bool => {
                let (yes, no) = self.booleans.labels();
                match text {
                    "t" | "true" | "1" => yes.into(),
                    "f" | "false" | "0" => no.into(),
                    _ => text.into(),
                }
            }
            _ => text.into(),
        }
    }

    /// Keep the exact decimal string. Even a very large NUMERIC or a value with
    /// significant trailing zeros must survive display without an f64 conversion.
    pub fn number(self, value: &str) -> String {
        let sign_len = usize::from(value.starts_with(['-', '+']));
        let (sign, rest) = value.split_at(sign_len);
        let (body, exponent) = rest.split_at(rest.find(['e', 'E']).unwrap_or(rest.len()));
        let (integer, fraction) = body.split_at(body.find('.').unwrap_or(body.len()));
        if integer.is_empty()
            || !integer.bytes().all(|c| c.is_ascii_digit())
            || !fraction
                .strip_prefix('.')
                .unwrap_or_default()
                .bytes()
                .all(|c| c.is_ascii_digit())
        {
            return value.to_owned();
        }
        let separator = match self.grouping {
            Grouping::None => None,
            Grouping::Space => Some('\u{202f}'),
            Grouping::Punctuation => Some(if self.decimal_comma { '.' } else { ',' }),
        };
        let mut result = String::with_capacity(value.len() + integer.len());
        result.push_str(sign);
        for (i, digit) in integer.bytes().enumerate() {
            if let Some(separator) = separator
                && i > 0
                && (integer.len() - i).is_multiple_of(3)
            {
                result.push(separator);
            }
            result.push(digit as char);
        }
        if let Some(fraction) = fraction.strip_prefix('.') {
            result.push(if self.decimal_comma { ',' } else { '.' });
            result.push_str(fraction);
        }
        result.push_str(exponent);
        result
    }

    fn clock(self, clock: NaiveTime, fraction: &str, zone: &str) -> String {
        if self.twelve_hour {
            let separator = if zone.starts_with(['-', '+']) {
                " "
            } else {
                ""
            };
            format!(
                "{}{fraction} {}{separator}{zone}",
                clock.format("%I:%M:%S"),
                clock.format("%p")
            )
        } else {
            format!("{}{fraction}{zone}", clock.format("%H:%M:%S"))
        }
    }

    /// Only driver-identified temporal columns are eligible. Unknown date
    /// styles, MySQL durations, infinities and SQLite TEXT stay unchanged.
    fn temporal(self, value: &str, ty: Temporal) -> Option<String> {
        use Temporal::*;
        let with_zone = ty == TimestampWithZone && self.zone != TimeZone::Source;
        if self.date == DateStyle::Iso && !self.twelve_hour && !with_zone {
            return None;
        }
        let date_only = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
        if ty == Date {
            return Some(date_only(value)?.format(self.date.pattern()).to_string());
        }
        let (mut date, time) = match ty {
            Timestamp | TimestampWithZone => {
                let (day, time) = value.split_once([' ', 'T'])?;
                (Some(date_only(day)?), time)
            }
            _ => (None, value),
        };
        let hms = time.get(..8)?;
        let mut clock = NaiveTime::parse_from_str(hms, "%H:%M:%S").ok()?;
        let suffix = &time[8..];
        let (fraction, zone) = if let Some(digits) = suffix.strip_prefix('.') {
            let places = digits.bytes().take_while(u8::is_ascii_digit).count();
            if places == 0 {
                return None;
            }
            suffix.split_at(1 + places)
        } else {
            ("", suffix)
        };
        if !zone.is_empty() && !matches!(ty, TimestampWithZone | TimeWithZone) {
            return None;
        }
        let mut offset = zone.to_owned();
        if with_zone {
            let stamp = DateTime::parse_from_str(
                &format!("{}T{hms}{}", date?, zone.trim()),
                "%Y-%m-%dT%H:%M:%S%#z",
            )
            .ok()?;
            let converted = match self.zone {
                TimeZone::Utc => stamp.with_timezone(&Utc).fixed_offset(),
                TimeZone::Local => stamp.with_timezone(&Local).fixed_offset(),
                TimeZone::Source => unreachable!(),
            };
            date = Some(converted.date_naive());
            clock = converted.time();
            offset = format!(" {}", converted.offset());
        }
        let time = self.clock(clock, fraction, &offset);
        Some(if let Some(day) = date {
            format!("{} {time}", day.format(self.date.pattern()))
        } else {
            time
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(s: &str) -> Cell {
        Cell::new(s, Kind::Text)
    }
    fn styled() -> GridOptions {
        GridOptions {
            date: DateStyle::DayFirst,
            twelve_hour: true,
            decimal_comma: true,
            grouping: Grouping::Punctuation,
            booleans: BooleanStyle::Binary,
            nulls: NullStyle::Dash,
            ..Default::default()
        }
    }

    #[test]
    fn decimal_preview_is_exact_and_keeps_source_text() {
        let value = Cell::new("-123456789012345678901.2300001e+15", Kind::Number);
        let style = styled();
        assert_eq!(
            style.display(&value, None),
            "-123.456.789.012.345.678.901,2300001e+15"
        );
        assert_eq!(value.text, "-123456789012345678901.2300001e+15");
        assert_eq!(style.display(&text("123456.78"), None), "123456.78");
        for raw in ["NaN", "-Infinity", "+Infinity", "-0", "0e-12"] {
            assert_eq!(style.number(raw), raw);
        }
        let space = GridOptions {
            grouping: Grouping::Space,
            ..Default::default()
        };
        assert_eq!(space.number("-1023456.000"), "-1\u{202f}023\u{202f}456.000");
    }

    #[test]
    fn null_empty_string_and_literal_remain_distinct() {
        let options = styled();
        assert_eq!(options.display(&Cell::null(), Some(Temporal::Date)), "—");
        assert_eq!(options.display(&text("—"), None), "\"—\"");
        assert_eq!(options.display(&text(""), None), "\"\"");
        assert_eq!(options.display(&text("NULL"), None), "\"NULL\"");
        assert_eq!(options.display(&text("t"), None), "t");
        assert_eq!(options.display(&Cell::new("t", Kind::Bool), None), "1");
        assert_eq!(options.display(&Cell::new("f", Kind::Bool), None), "0");
    }

    #[test]
    fn only_typed_temporal_columns_change() {
        let source = text("2026-12-17 19:45:00.123400+03");
        let style = styled();
        assert_eq!(style.display(&source, None), source.text);
        assert_eq!(
            style.display(&source, Some(Temporal::TimestampWithZone)),
            "17.12.2026 07:45:00.123400 PM +03"
        );
        assert_eq!(
            style.display(&text("2026-12-17"), Some(Temporal::Date)),
            "17.12.2026"
        );
        assert_eq!(
            style.display(&text("00:00:00.700000"), Some(Temporal::Time)),
            "12:00:00.700000 AM"
        );
        assert_eq!(
            style.display(&text("12:35:10+02"), Some(Temporal::TimeWithZone)),
            "12:35:10 PM +02"
        );
        for value in [
            "infinity",
            "0000-00-00",
            "2026-02-29",
            "not a date",
            "2026-12-17 BC",
        ] {
            assert_eq!(style.display(&text(value), Some(Temporal::Date)), value);
        }
        for value in ["-114:00:00", "102:12:34", "24:00:00", "дата"] {
            assert_eq!(style.display(&text(value), Some(Temporal::Time)), value);
        }
    }

    #[test]
    fn time_zone_conversion_requires_timestamp_with_offset() {
        let style = GridOptions {
            zone: TimeZone::Utc,
            ..Default::default()
        };
        let ty = Some(Temporal::TimestampWithZone);
        assert_eq!(
            style.display(&text("2026-12-17 01:45:00.12000+03"), ty),
            "2026-12-16 22:45:00.12000 +00:00"
        );
        assert_eq!(
            style.display(&text("2026-12-17 23:59:59.1234567 -02:30"), ty),
            "2026-12-18 02:29:59.1234567 +00:00"
        );
        let naive = "2026-12-17 23:59:59.7500";
        assert_eq!(
            style.display(&text(naive), Some(Temporal::Timestamp)),
            naive
        );
        assert_eq!(style.display(&text(naive), ty), naive);
    }

    #[test]
    fn previews_trim_by_unicode_scalar_without_changing_the_value() {
        let prefs = GridOptions {
            preview_chars: 80,
            ..Default::default()
        };
        let value = text(&"ё".repeat(90));
        assert_eq!(prefs.display(&value, None), format!("{}…", "ё".repeat(80)));
        assert_eq!(value.text, "ё".repeat(90));
        assert_eq!(prefs.display(&text(&"ё".repeat(80)), None), "ё".repeat(80));
    }
}
