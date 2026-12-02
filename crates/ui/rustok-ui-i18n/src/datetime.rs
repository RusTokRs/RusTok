/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::fmt;
use std::sync::OnceLock;

use chrono::{DateTime as ChronoDateTime, Datelike, NaiveDate, NaiveDateTime, Timelike};
use fluent_bundle::{FluentArgs, FluentValue};
use fluent_syntax::ast;
use icu_datetime::fieldsets::{T, YMD, YMDE, YMDET, YMDT};
use icu_datetime::input::{Date, DateTime, Time};
use icu_datetime::{DateTimeFormatter, NoCalendarFormatter};
use icu_locale::Locale;

use crate::formatting::{FormattingFailure, mark_format_failure};
use crate::normalize_unicode_locale;

/// Date fields and length for localized display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiDateStyle {
    /// Numeric date.
    Short,
    /// Abbreviated month where appropriate.
    Medium,
    /// Long month name where appropriate.
    Long,
    /// Long date including the weekday.
    Full,
}

/// Time fields for localized display without time-zone names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTimeStyle {
    /// Hours and minutes.
    Short,
    /// Hours, minutes and seconds.
    Medium,
}

/// A bounded date/time display failure; raw input values are not retained.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateTimeFormatError {
    /// The complete Unicode locale is invalid or too long.
    InvalidLocale,
    /// Neither date nor time was selected.
    MissingStyle,
    /// ICU4X could not construct the requested formatter.
    FormatterUnavailable,
    /// Invalid or out-of-range ISO calendar date/time or UTC timestamp.
    InvalidDateTime,
    /// A date-only input cannot supply requested time fields.
    MissingTime,
}

impl fmt::Display for DateTimeFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLocale => "Invalid date/time formatting locale",
            Self::MissingStyle => "Date or time style is required",
            Self::FormatterUnavailable => "Date/time formatter is unavailable",
            Self::InvalidDateTime => "Invalid or out-of-range date/time",
            Self::MissingTime => "Date/time input has no time fields",
        })
    }
}

impl std::error::Error for DateTimeFormatError {}

enum Formatter {
    Date(Box<DateTimeFormatter<YMD>>),
    FullDate(Box<DateTimeFormatter<YMDE>>),
    Time(Box<NoCalendarFormatter<T>>),
    DateTime(Box<DateTimeFormatter<YMDT>>),
    FullDateTime(Box<DateTimeFormatter<YMDET>>),
}

/// Reusable ICU4X formatter bound to a complete Unicode locale.
///
/// Inputs are ISO Gregorian calendar values or UTC Unix milliseconds. ICU4X
/// converts dates to the locale's supported calendar and honors its hour-cycle
/// preferences. This type never reads the host clock or infers a time zone.
/// Convert instants to the desired local wall time before calling `format`.
pub struct UiDateTimeFormatter {
    formatter: Formatter,
}

impl UiDateTimeFormatter {
    /// Create a formatter for at least one date or time style.
    pub fn new(
        locale: &str,
        date_style: Option<UiDateStyle>,
        time_style: Option<UiTimeStyle>,
    ) -> Result<Self, DateTimeFormatError> {
        let locale = normalize_unicode_locale(locale)
            .and_then(|locale| locale.parse::<Locale>().ok())
            .ok_or(DateTimeFormatError::InvalidLocale)?;
        let prefs = (&locale).into();
        let formatter = match (date_style, time_style) {
            (None, None) => return Err(DateTimeFormatError::MissingStyle),
            (None, Some(time)) => NoCalendarFormatter::try_new(
                prefs,
                match time {
                    UiTimeStyle::Short => T::hm(),
                    UiTimeStyle::Medium => T::hms(),
                },
            ).map(|formatter| Formatter::Time(Box::new(formatter))),
            (Some(UiDateStyle::Full), None) =>
                DateTimeFormatter::try_new(prefs, YMDE::long())
                    .map(|formatter| Formatter::FullDate(Box::new(formatter))),
            (Some(UiDateStyle::Full), Some(time)) => {
                let fields = match time {
                    UiTimeStyle::Short => YMDE::long().with_time_hm(),
                    UiTimeStyle::Medium => YMDE::long().with_time_hms(),
                };
                DateTimeFormatter::try_new(prefs, fields)
                    .map(|formatter| Formatter::FullDateTime(Box::new(formatter)))
            }
            (Some(style), time) => {
                let fields = match style {
                    UiDateStyle::Short => YMD::short(),
                    UiDateStyle::Medium => YMD::medium(),
                    UiDateStyle::Long | UiDateStyle::Full => YMD::long(),
                };
                match time {
                    None => DateTimeFormatter::try_new(prefs, fields)
                        .map(|formatter| Formatter::Date(Box::new(formatter))),
                    Some(time) => {
                        let fields = match time {
                            UiTimeStyle::Short => fields.with_time_hm(),
                            UiTimeStyle::Medium => fields.with_time_hms(),
                        };
                        DateTimeFormatter::try_new(prefs, fields)
                            .map(|formatter| Formatter::DateTime(Box::new(formatter)))
                    }
                }
            }
        }.map_err(|_| DateTimeFormatError::FormatterUnavailable)?;
        Ok(Self { formatter })
    }

    /// Format an ISO date (`YYYY-MM-DD`) or wall time
    /// (`YYYY-MM-DDTHH:MM:SS`, optionally followed by `Z`).
    ///
    /// Years 1–9999 are supported. Offsets, fractional seconds, leap seconds
    /// and ambiguous date spellings are rejected. A trailing Z declares UTC;
    /// the value is displayed without converting to another time zone.
    pub fn format(&self, value: &str) -> Result<String, DateTimeFormatError> {
        let (date, time) = parse_iso(value)?;
        self.format_parts(date, time)
    }

    /// Format an instant in UTC from signed Unix milliseconds, without
    /// interpreting the current machine's time zone.
    pub fn format_unix_millis(&self, millis: i64) -> Result<String, DateTimeFormatError> {
        let datetime = ChronoDateTime::from_timestamp_millis(millis)
            .ok_or(DateTimeFormatError::InvalidDateTime)?.naive_utc();
        self.format_parts(datetime.date(), Some(datetime))
    }

    fn format_parts(
        &self,
        date: NaiveDate,
        datetime: Option<NaiveDateTime>,
    ) -> Result<String, DateTimeFormatError> {
        if !(1..=9999).contains(&date.year()) {
            return Err(DateTimeFormatError::InvalidDateTime);
        }
        let date = Date::try_new_iso(
            date.year(),
            u8::try_from(date.month()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            u8::try_from(date.day()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
        ).map_err(|_| DateTimeFormatError::InvalidDateTime)?;
        match &self.formatter {
            Formatter::Date(formatter) => return Ok(formatter.format(&date).to_string()),
            Formatter::FullDate(formatter) => return Ok(formatter.format(&date).to_string()),
            _ => {}
        }
        let datetime = datetime.ok_or(DateTimeFormatError::MissingTime)?;
        let time = Time::try_new(
            u8::try_from(datetime.hour()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            u8::try_from(datetime.minute()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            u8::try_from(datetime.second()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            datetime.nanosecond(),
        ).map_err(|_| DateTimeFormatError::InvalidDateTime)?;
        let result = match &self.formatter {
            Formatter::Date(formatter) => formatter.format(&date).to_string(),
            Formatter::FullDate(formatter) => formatter.format(&date).to_string(),
            Formatter::Time(formatter) => formatter.format(&time).to_string(),
            Formatter::DateTime(formatter) => formatter.format(&DateTime { date, time }).to_string(),
            Formatter::FullDateTime(formatter) => formatter.format(&DateTime { date, time }).to_string(),
        };
        Ok(result)
    }
}

fn parse_iso(value: &str) -> Result<(NaiveDate, Option<NaiveDateTime>), DateTimeFormatError> {
    // Bound work before parsing or slicing; do not retain invalid values.
    if !matches!(value.len(), 10 | 19 | 20) {
        return Err(DateTimeFormatError::InvalidDateTime);
    }
    let value = match value.len() {
        20 => value.strip_suffix('Z').ok_or(DateTimeFormatError::InvalidDateTime)?,
        _ => value,
    };
    if !value.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 => byte == b'-',
        10 => byte == b'T',
        13 | 16 => byte == b':',
        _ => byte.is_ascii_digit(),
    }) {
        return Err(DateTimeFormatError::InvalidDateTime);
    }
    if value.len() == 10 {
        let date = NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .map_err(|_| DateTimeFormatError::InvalidDateTime)?;
        return Ok((date, None));
    }
    let datetime = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .map_err(|_| DateTimeFormatError::InvalidDateTime)?;
    // Chrono represents leap seconds as a nanosecond value >= 1e9.
    if datetime.nanosecond() >= 1_000_000_000 {
        return Err(DateTimeFormatError::InvalidDateTime);
    }
    Ok((datetime.date(), Some(datetime)))
}

fn parse_styles(named: &FluentArgs) -> Option<(Option<UiDateStyle>, Option<UiTimeStyle>)> {
    let mut date = None;
    let mut time = None;
    for (key, value) in named.iter() {
        let FluentValue::String(value) = value else { return None };
        match key {
            "dateStyle" => date = Some(match value.as_ref() {
                "short" => UiDateStyle::Short,
                "medium" => UiDateStyle::Medium,
                "long" => UiDateStyle::Long,
                "full" => UiDateStyle::Full,
                _ => return None,
            }),
            "timeStyle" => time = Some(match value.as_ref() {
                "short" => UiTimeStyle::Short,
                "medium" => UiTimeStyle::Medium,
                _ => return None,
            }),
            _ => return None,
        }
    }
    if date.is_none() && time.is_none() {
        date = Some(UiDateStyle::Medium);
    }
    Some((date, time))
}

fn style_index(date: Option<UiDateStyle>, time: Option<UiTimeStyle>) -> usize {
    let date = match date {
        None => 0,
        Some(UiDateStyle::Short) => 1,
        Some(UiDateStyle::Medium) => 2,
        Some(UiDateStyle::Long) => 3,
        Some(UiDateStyle::Full) => 4,
    };
    let time = match time {
        None => 0,
        Some(UiTimeStyle::Short) => 1,
        Some(UiTimeStyle::Medium) => 2,
    };
    date * 3 + time
}

/// Lazily constructed, finite style cache per bundle (14 usable combinations).
pub(crate) struct DateTimeCache {
    locale: String,
    formatters: [OnceLock<Result<UiDateTimeFormatter, DateTimeFormatError>>; 15],
}

impl DateTimeCache {
    pub(crate) fn new(locale: &str) -> Self {
        Self {
            locale: locale.to_string(),
            formatters: std::array::from_fn(|_| OnceLock::new()),
        }
    }

    pub(crate) fn format<'a>(
        &self,
        positional: &[FluentValue<'a>],
        named: &FluentArgs,
    ) -> FluentValue<'a> {
        let result = (|| {
            let [value] = positional else { return None };
            let (date, time) = parse_styles(named)?;
            let formatter = self.formatters.get(style_index(date, time))?
                .get_or_init(|| UiDateTimeFormatter::new(&self.locale, date, time))
                .as_ref().ok()?;
            match value {
                FluentValue::String(value) => formatter.format(value).ok(),
                FluentValue::Number(number) if number.value.is_finite()
                    && number.value.fract() == 0.0 => {
                    let millis = number.value.to_string().parse::<i64>().ok()?;
                    formatter.format_unix_millis(millis).ok()
                }
                _ => None,
            }
        })();
        match result {
            Some(value) => value.into(),
            None => {
                mark_format_failure(FormattingFailure::DateTime);
                FluentValue::Error
            }
        }
    }
}

pub(crate) fn valid_datetime_call(arguments: &ast::CallArguments<&str>) -> bool {
    if arguments.positional.len() != 1 {
        return false;
    }
    let mut named = FluentArgs::new();
    for argument in &arguments.named {
        let ast::InlineExpression::StringLiteral { value } = &argument.value else {
            return false;
        };
        named.set(argument.name.name, *value);
    }
    let Some((_, time_style)) = parse_styles(&named) else {
        return false;
    };
    match arguments.positional.first() {
        Some(ast::InlineExpression::StringLiteral { value }) => parse_iso(value)
            .is_ok_and(|(date, time)| (1..=9999).contains(&date.year())
                && (time_style.is_none() || time.is_some())),
        Some(ast::InlineExpression::NumberLiteral { value }) => value.parse::<i64>()
            .ok()
            .and_then(ChronoDateTime::from_timestamp_millis)
            .is_some_and(|date| (1..=9999).contains(&date.year())),
        _ => true,
    }
}
