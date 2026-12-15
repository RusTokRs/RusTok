/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{
    DateTime as ChronoDateTime, Datelike, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone,
    Timelike, Utc,
};
use chrono_tz::Tz;
use fluent_bundle::types::FluentType;
use fluent_bundle::{FluentArgs, FluentValue};
use fluent_syntax::{ast, unicode::unescape_unicode_to_string};
use icu_datetime::fieldsets::enums::{CalendarPeriodFieldSet, DateFieldSet};
use icu_datetime::fieldsets::zone::{
    GenericLong, GenericShort, LocalizedOffsetLong, LocalizedOffsetShort, SpecificLong,
    SpecificShort,
};
use icu_datetime::fieldsets::{Combo, D, DE, E, M, MD, MDE, T, Y, YM, YMD, YMDE, YMDET, YMDT};
use icu_datetime::input::{
    Date, DateTime, Time, TimeZone as IcuTimeZone, UtcOffset, ZonedDateTime,
};
use icu_datetime::options::{Alignment, Length, SubsecondDigits, YearStyle};
use icu_datetime::{DateTimeFormatter, DateTimeFormatterPreferences, NoCalendarFormatter};
use icu_locale::Locale;

use crate::decimal::{bounded_integer, is_safe_fluent_number, valid_number_literal};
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
    /// A recognized date/time preference key has an invalid value.
    InvalidPreference,
    /// Neither date nor time was selected.
    MissingStyle,
    /// ICU4X could not construct the requested formatter.
    FormatterUnavailable,
    /// Invalid or out-of-range ISO calendar date/time or UTC timestamp.
    InvalidDateTime,
    /// A date-only input cannot supply requested time fields.
    MissingTime,
    /// The explicit time-zone name is invalid or absent from the bundled IANA database.
    InvalidTimeZone,
    /// A local wall time occurs twice during a time-zone transition.
    AmbiguousLocalTime,
    /// A local wall time does not exist because of a time-zone transition.
    NonexistentLocalTime,
}

impl fmt::Display for DateTimeFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLocale => "Invalid date/time formatting locale",
            Self::InvalidPreference => {
                "Invalid calendar, hour-cycle or numbering-system preference"
            }
            Self::MissingStyle => "Date or time style is required",
            Self::FormatterUnavailable => "Date/time formatter is unavailable",
            Self::InvalidDateTime => "Invalid or out-of-range date/time",
            Self::MissingTime => "Date/time input has no time fields",
            Self::InvalidTimeZone => "Invalid or unsupported IANA time zone",
            Self::AmbiguousLocalTime => {
                "Ambiguous local time; provide an explicit offset or UTC instant"
            }
            Self::NonexistentLocalTime => "Local time does not exist in the specified time zone",
        })
    }
}

impl std::error::Error for DateTimeFormatError {}

enum Formatter {
    Date(Box<DateTimeFormatter<YMD>>),
    FullDate(Box<DateTimeFormatter<YMDE>>),
    DateComponents(Box<DateTimeFormatter<DateFieldSet>>),
    CalendarPeriod(Box<DateTimeFormatter<CalendarPeriodFieldSet>>),
    Time(Box<NoCalendarFormatter<T>>),
    ShortOffset(Box<NoCalendarFormatter<Combo<T, LocalizedOffsetShort>>>),
    LongOffset(Box<NoCalendarFormatter<Combo<T, LocalizedOffsetLong>>>),
    SpecificShort(Box<NoCalendarFormatter<Combo<T, SpecificShort>>>),
    SpecificLong(Box<NoCalendarFormatter<Combo<T, SpecificLong>>>),
    GenericShort(Box<NoCalendarFormatter<Combo<T, GenericShort>>>),
    GenericLong(Box<NoCalendarFormatter<Combo<T, GenericLong>>>),
    DateTime(Box<DateTimeFormatter<YMDT>>),
    FullDateTime(Box<DateTimeFormatter<YMDET>>),
}

/// Reusable ICU4X formatter bound to a complete Unicode locale.
///
/// Inputs are ISO Gregorian calendar values or UTC Unix milliseconds. ICU4X
/// converts dates to the locale's supported calendar and honors its hour-cycle
/// preferences. This type never reads the host clock or infers a time zone.
/// Use the explicit time-zone methods for IANA conversion, or `format` for
/// already-resolved wall time. The caller always chooses the zone.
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
        // The infallible conversion drops unrecognized values of known keys.
        // A requested calendar must not silently turn into the locale default.
        let prefs = DateTimeFormatterPreferences::from_locale_strict(&locale)
            .map_err(|_| DateTimeFormatError::InvalidPreference)?;
        Self::from_preferences(prefs, date_style, time_style)
    }

    fn from_preferences(
        prefs: DateTimeFormatterPreferences,
        date_style: Option<UiDateStyle>,
        time_style: Option<UiTimeStyle>,
    ) -> Result<Self, DateTimeFormatError> {
        let formatter = match (date_style, time_style) {
            (None, None) => return Err(DateTimeFormatError::MissingStyle),
            (None, Some(time)) => NoCalendarFormatter::try_new(
                prefs,
                match time {
                    UiTimeStyle::Short => T::hm(),
                    UiTimeStyle::Medium => T::hms(),
                },
            )
            .map(|formatter| Formatter::Time(Box::new(formatter))),
            (Some(UiDateStyle::Full), None) => DateTimeFormatter::try_new(prefs, YMDE::long())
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
        }
        .map_err(|_| DateTimeFormatError::FormatterUnavailable)?;
        Ok(Self { formatter })
    }

    fn from_date_components(
        prefs: DateTimeFormatterPreferences,
        components: DateComponents,
    ) -> Result<Self, DateTimeFormatError> {
        let fields = components
            .field_set()
            .ok_or(DateTimeFormatError::MissingStyle)?;
        let formatter = match fields {
            DateComponentFields::Date(fields) => DateTimeFormatter::try_new(prefs, fields)
                .map(|formatter| Formatter::DateComponents(Box::new(formatter))),
            DateComponentFields::Period(fields) => DateTimeFormatter::try_new(prefs, fields)
                .map(|formatter| Formatter::CalendarPeriod(Box::new(formatter))),
        }
        .map_err(|_| DateTimeFormatError::FormatterUnavailable)?;
        Ok(Self { formatter })
    }

    fn from_components(
        prefs: DateTimeFormatterPreferences,
        components: TimeComponents,
    ) -> Result<Self, DateTimeFormatError> {
        let fields = components
            .field_set()
            .ok_or(DateTimeFormatError::MissingStyle)?;
        let formatter = match components.zone_name {
            None => NoCalendarFormatter::try_new(prefs, fields)
                .map(|formatter| Formatter::Time(Box::new(formatter))),
            Some(ZoneNameStyle::ShortOffset) => {
                NoCalendarFormatter::try_new(prefs, fields.with_zone(LocalizedOffsetShort))
                    .map(|formatter| Formatter::ShortOffset(Box::new(formatter)))
            }
            Some(ZoneNameStyle::LongOffset) => {
                NoCalendarFormatter::try_new(prefs, fields.with_zone(LocalizedOffsetLong))
                    .map(|formatter| Formatter::LongOffset(Box::new(formatter)))
            }
            Some(ZoneNameStyle::SpecificShort) => {
                NoCalendarFormatter::try_new(prefs, fields.with_zone(SpecificShort))
                    .map(|formatter| Formatter::SpecificShort(Box::new(formatter)))
            }
            Some(ZoneNameStyle::SpecificLong) => {
                NoCalendarFormatter::try_new(prefs, fields.with_zone(SpecificLong))
                    .map(|formatter| Formatter::SpecificLong(Box::new(formatter)))
            }
            Some(ZoneNameStyle::GenericShort) => {
                NoCalendarFormatter::try_new(prefs, fields.with_zone(GenericShort))
                    .map(|formatter| Formatter::GenericShort(Box::new(formatter)))
            }
            Some(ZoneNameStyle::GenericLong) => {
                NoCalendarFormatter::try_new(prefs, fields.with_zone(GenericLong))
                    .map(|formatter| Formatter::GenericLong(Box::new(formatter)))
            }
        }
        .map_err(|_| DateTimeFormatError::FormatterUnavailable)?;
        Ok(Self { formatter })
    }

    /// Format an ISO date, an offset-free wall time, or an explicit instant.
    ///
    /// Years 1–9999 are supported. Date/time strings use the same strict
    /// grammar as the zoned API, including optional 1–9 fractional digits.
    /// Offset-bearing timestamps are displayed in UTC, like Unix milliseconds;
    /// offset-free wall times retain their fields. No host zone is inferred.
    pub fn format(&self, value: &str) -> Result<String, DateTimeFormatError> {
        let (date, time) = resolve_unzoned_datetime(value)?;
        self.format_parts(date, time)
    }

    /// Format an instant in UTC from signed Unix milliseconds, without
    /// interpreting the current machine's time zone.
    pub fn format_unix_millis(&self, millis: i64) -> Result<String, DateTimeFormatError> {
        self.format_unix_in_zone(millis, chrono_tz::UTC)
    }

    /// Format an instant or unambiguous local wall time in an explicit IANA zone.
    ///
    /// Accepts YYYY-MM-DDTHH:MM:SS with optional 1–9 fractional digits and
    /// optional Z or ±HH:MM offset. An offset-bearing value specifies an instant;
    /// a value without an offset specifies local wall time in the target zone.
    /// Ambiguous and nonexistent local times are rejected, not silently adjusted.
    /// Date-only inputs cannot identify an instant or local time.
    /// Existing date/time styles display at most whole seconds.
    pub fn format_in_time_zone(
        &self,
        value: &str,
        time_zone: &str,
    ) -> Result<String, DateTimeFormatError> {
        self.format_in_zone(value, parse_time_zone(time_zone)?)
    }

    /// Format signed Unix milliseconds in an explicit IANA zone, including DST.
    ///
    /// No host clock, local zone, or runtime zone database lookup is used.
    pub fn format_unix_millis_in_time_zone(
        &self,
        millis: i64,
        time_zone: &str,
    ) -> Result<String, DateTimeFormatError> {
        self.format_unix_in_zone(millis, parse_time_zone(time_zone)?)
    }

    fn format_in_zone(&self, value: &str, zone: Tz) -> Result<String, DateTimeFormatError> {
        let local = resolve_zoned_datetime(value, zone)?;
        self.format_parts(local.date(), Some(local))
    }

    fn format_unix_in_zone(&self, millis: i64, zone: Tz) -> Result<String, DateTimeFormatError> {
        let local = resolve_zoned_millis(millis, zone)?;
        self.format_parts(local.date(), Some(local))
    }

    fn format_parts(
        &self,
        date: NaiveDate,
        datetime: Option<NaiveDateTime>,
    ) -> Result<String, DateTimeFormatError> {
        self.format_parts_with_zone(date, datetime, None)
    }

    fn format_parts_with_zone(
        &self,
        date: NaiveDate,
        datetime: Option<NaiveDateTime>,
        zone: Option<(Tz, UtcOffset)>,
    ) -> Result<String, DateTimeFormatError> {
        if !(1..=9999).contains(&date.year()) {
            return Err(DateTimeFormatError::InvalidDateTime);
        }
        let date = Date::try_new_iso(
            date.year(),
            u8::try_from(date.month()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            u8::try_from(date.day()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
        )
        .map_err(|_| DateTimeFormatError::InvalidDateTime)?;
        match &self.formatter {
            Formatter::Date(formatter) => return Ok(formatter.format(&date).to_string()),
            Formatter::FullDate(formatter) => return Ok(formatter.format(&date).to_string()),
            Formatter::DateComponents(formatter) => return Ok(formatter.format(&date).to_string()),
            Formatter::CalendarPeriod(formatter) => return Ok(formatter.format(&date).to_string()),
            _ => {}
        }
        let datetime = datetime.ok_or(DateTimeFormatError::MissingTime)?;
        let time = Time::try_new(
            u8::try_from(datetime.hour()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            u8::try_from(datetime.minute()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            u8::try_from(datetime.second()).map_err(|_| DateTimeFormatError::InvalidDateTime)?,
            datetime.nanosecond(),
        )
        .map_err(|_| DateTimeFormatError::InvalidDateTime)?;
        // The named field sets require an IANA identity and a reference time.
        // Supply the offset from chrono-tz so ICU can identify the correct
        // occurrence of an ambiguous local time without resolving it again.
        let named_zone = || {
            let (iana, offset) = zone.ok_or(DateTimeFormatError::InvalidTimeZone)?;
            let info = IcuTimeZone::from_iana_id(iana.name())
                .with_offset(Some(offset))
                .at_date_time(DateTime { date, time });
            Ok::<_, DateTimeFormatError>(ZonedDateTime {
                date,
                time,
                zone: info,
            })
        };
        let result = match &self.formatter {
            Formatter::Date(formatter) => formatter.format(&date).to_string(),
            Formatter::FullDate(formatter) => formatter.format(&date).to_string(),
            Formatter::DateComponents(formatter) => formatter.format(&date).to_string(),
            Formatter::CalendarPeriod(formatter) => formatter.format(&date).to_string(),
            Formatter::Time(formatter) => formatter.format(&time).to_string(),
            Formatter::ShortOffset(formatter) => formatter
                .format(&ZonedDateTime {
                    date,
                    time,
                    zone: zone.ok_or(DateTimeFormatError::InvalidTimeZone)?.1,
                })
                .to_string(),
            Formatter::LongOffset(formatter) => formatter
                .format(&ZonedDateTime {
                    date,
                    time,
                    zone: zone.ok_or(DateTimeFormatError::InvalidTimeZone)?.1,
                })
                .to_string(),
            Formatter::SpecificShort(formatter) => formatter.format(&named_zone()?).to_string(),
            Formatter::SpecificLong(formatter) => formatter.format(&named_zone()?).to_string(),
            Formatter::GenericShort(formatter) => formatter.format(&named_zone()?).to_string(),
            Formatter::GenericLong(formatter) => formatter.format(&named_zone()?).to_string(),
            Formatter::DateTime(formatter) => {
                formatter.format(&DateTime { date, time }).to_string()
            }
            Formatter::FullDateTime(formatter) => {
                formatter.format(&DateTime { date, time }).to_string()
            }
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
        20 => value
            .strip_suffix('Z')
            .ok_or(DateTimeFormatError::InvalidDateTime)?,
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

// Bound the time-zone identifier before attempting a lookup. The database is
// compiled into chrono-tz; this is not a path or an environment variable.
const MAX_TIME_ZONE_LEN: usize = 128;

fn parse_time_zone(value: &str) -> Result<Tz, DateTimeFormatError> {
    if value.is_empty() || value.len() > MAX_TIME_ZONE_LEN || !value.is_ascii() {
        return Err(DateTimeFormatError::InvalidTimeZone);
    }
    // IANA identifiers are ASCII case-insensitive for ECMA-402 consumers.
    // Preserve the fast canonical lookup; only noncanonical spelling needs
    // to search the finite, compiled database (never the host environment).
    value.parse::<Tz>().or_else(|_| {
        chrono_tz::TZ_VARIANTS
            .iter()
            .copied()
            .find(|zone| zone.name().eq_ignore_ascii_case(value))
            .ok_or(DateTimeFormatError::InvalidTimeZone)
    })
}

fn valid_year(datetime: NaiveDateTime) -> Result<NaiveDateTime, DateTimeFormatError> {
    if (1..=9999).contains(&datetime.year()) {
        Ok(datetime)
    } else {
        Err(DateTimeFormatError::InvalidDateTime)
    }
}

fn convert_instant(
    instant: ChronoDateTime<Utc>,
    zone: Tz,
) -> Result<NaiveDateTime, DateTimeFormatError> {
    // Bound the instant before offset arithmetic and the converted wall time
    // afterward. This also rejects a rollover into year 0 or 10000.
    valid_year(instant.naive_utc())?;
    valid_year(instant.with_timezone(&zone).naive_local())
}

fn resolve_zoned_millis(millis: i64, zone: Tz) -> Result<NaiveDateTime, DateTimeFormatError> {
    let instant = ChronoDateTime::from_timestamp_millis(millis)
        .ok_or(DateTimeFormatError::InvalidDateTime)?;
    convert_instant(instant, zone)
}

fn resolve_zoned_datetime(value: &str, zone: Tz) -> Result<NaiveDateTime, DateTimeFormatError> {
    convert_instant(resolve_zoned_instant(value, zone)?, zone)
}

fn resolve_local_instant(
    local: NaiveDateTime,
    zone: Tz,
) -> Result<ChronoDateTime<Utc>, DateTimeFormatError> {
    match zone.from_local_datetime(&local) {
        LocalResult::Single(instant) => Ok(instant.with_timezone(&Utc)),
        LocalResult::Ambiguous(_, _) => Err(DateTimeFormatError::AmbiguousLocalTime),
        LocalResult::None => Err(DateTimeFormatError::NonexistentLocalTime),
    }
}

fn resolve_zoned_instant(
    value: &str,
    zone: Tz,
) -> Result<ChronoDateTime<Utc>, DateTimeFormatError> {
    // Maximum length: 19 base + 10 fraction + 6 offset. Validate the exact
    // ASCII grammar ourselves because Chrono accepts more ISO spellings.
    if value.len() == 10 {
        let (date, _) = parse_iso(value)?;
        return if (1..=9999).contains(&date.year()) {
            Err(DateTimeFormatError::MissingTime)
        } else {
            Err(DateTimeFormatError::InvalidDateTime)
        };
    }
    if !(19..=35).contains(&value.len()) || !value.is_ascii() {
        return Err(DateTimeFormatError::InvalidDateTime);
    }
    let base = value
        .get(..19)
        .ok_or(DateTimeFormatError::InvalidDateTime)?;
    let (_, local) = parse_iso(base)?;
    let mut local = valid_year(local.ok_or(DateTimeFormatError::MissingTime)?)?;
    let mut suffix = value
        .get(19..)
        .ok_or(DateTimeFormatError::InvalidDateTime)?;
    if let Some(fraction) = suffix.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return Err(DateTimeFormatError::InvalidDateTime);
        }
        let (fraction, rest) = fraction.split_at(digits);
        let coefficient = fraction
            .parse::<u32>()
            .map_err(|_| DateTimeFormatError::InvalidDateTime)?;
        let power = u32::try_from(9 - digits).map_err(|_| DateTimeFormatError::InvalidDateTime)?;
        let nanos = coefficient * 10_u32.pow(power);
        local = local
            .with_nanosecond(nanos)
            .ok_or(DateTimeFormatError::InvalidDateTime)?;
        suffix = rest;
    }
    if suffix.is_empty() {
        // Resolve local wall time explicitly. Never pick one of the two
        // instants in an overlap or advance a nonexistent time over a gap.
        return resolve_local_instant(local, zone);
    }
    let offset_syntax = suffix.len() == 6
        && suffix.bytes().enumerate().all(|(index, byte)| match index {
            0 => matches!(byte, b'+' | b'-'),
            3 => byte == b':',
            _ => byte.is_ascii_digit(),
        });
    // RFC 3339 -00:00 denotes an unknown local offset. Do not treat it as an
    // explicit known instant here. Z and +00:00 are both supported.
    if suffix != "Z" && (!offset_syntax || suffix == "-00:00") {
        return Err(DateTimeFormatError::InvalidDateTime);
    }
    let instant = ChronoDateTime::parse_from_rfc3339(value)
        .map_err(|_| DateTimeFormatError::InvalidDateTime)?;
    Ok(instant.with_timezone(&Utc))
}

fn resolve_unzoned_datetime(
    value: &str,
) -> Result<(NaiveDate, Option<NaiveDateTime>), DateTimeFormatError> {
    if value.len() == 10 {
        let (date, _) = parse_iso(value)?;
        if !(1..=9999).contains(&date.year()) {
            return Err(DateTimeFormatError::InvalidDateTime);
        }
        return Ok((date, None));
    }
    let datetime = resolve_zoned_datetime(value, chrono_tz::UTC)?;
    Ok((datetime.date(), Some(datetime)))
}

// Explicit time components are distinct from style shortcuts. Keep authored
// fields separately so nested DATETIME calls inherit the original options.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ZoneNameStyle {
    ShortOffset,
    LongOffset,
    SpecificShort,
    SpecificLong,
    GenericShort,
    GenericLong,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct TimeComponents {
    hour: Option<bool>, // true requests two-digit column alignment
    minute: bool,
    second: bool,
    fraction: Option<usize>,
    zone_name: Option<ZoneNameStyle>,
}

impl TimeComponents {
    fn is_empty(self) -> bool {
        self == Self::default()
    }

    fn field_set(self) -> Option<T> {
        let padded = self.hour?;
        if !self.minute || (self.fraction.is_some() && !self.second) {
            return None;
        }
        let fields = match (self.second, self.fraction) {
            (false, None) => T::hm(),
            (true, None) => T::hms(),
            (true, Some(1)) => T::hmss(SubsecondDigits::S1),
            (true, Some(2)) => T::hmss(SubsecondDigits::S2),
            (true, Some(3)) => T::hmss(SubsecondDigits::S3),
            _ => return None,
        };
        Some(if padded {
            fields.with_alignment(Alignment::Column)
        } else {
            fields
        })
    }
}

// ICU4X supplies complete locale patterns for these field sets, not arbitrary
// independently sized fields. Reject combinations that cannot be expressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MonthWidth {
    Numeric,
    TwoDigit,
    Short,
    Long,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct DateComponents {
    year: bool,
    month: Option<MonthWidth>,
    day: Option<bool>,     // true requests two-digit column alignment
    weekday: Option<bool>, // true requests a long name
    era: bool,
}

enum DateComponentFields {
    Date(DateFieldSet),
    Period(CalendarPeriodFieldSet),
}

impl DateComponents {
    fn is_empty(self) -> bool {
        self == Self::default()
    }

    fn field_set(self) -> Option<DateComponentFields> {
        // The ICU year style can request an era but not an independent era
        // width. Admit only the abbreviated era with a standalone year or
        // a numeric date; other ECMA-402 era combinations remain unsupported.
        if self.era
            && (!self.year
                || self.weekday.is_some()
                || matches!(self.month, Some(MonthWidth::Short | MonthWidth::Long)))
        {
            return None;
        }
        let year_style = if self.era {
            YearStyle::WithEra
        } else {
            YearStyle::Full
        };
        let length = match self.month {
            Some(MonthWidth::Long) => Length::Long,
            Some(MonthWidth::Short) => Length::Medium,
            Some(MonthWidth::Numeric | MonthWidth::TwoDigit) => Length::Short,
            None if self.weekday == Some(true) => Length::Long,
            None if self.weekday == Some(false) => Length::Medium,
            None if self.year => Length::Medium,
            None => Length::Short,
        };
        // Column alignment applies to all numeric fields in the pattern.
        // Do not silently change one requested width to match another.
        if let (Some(month), Some(day_padded)) = (self.month, self.day) {
            if matches!(month, MonthWidth::Numeric | MonthWidth::TwoDigit)
                && (month == MonthWidth::TwoDigit) != day_padded
            {
                return None;
            }
        }
        if let (Some(_), Some(long_weekday)) = (self.month, self.weekday) {
            if long_weekday != (length == Length::Long) {
                return None;
            }
        }
        let alignment = if self.month == Some(MonthWidth::TwoDigit) || self.day == Some(true) {
            Alignment::Column
        } else {
            Alignment::Auto
        };
        use DateComponentFields::{Date, Period};
        Some(
            match (
                self.year,
                self.month.is_some(),
                self.day.is_some(),
                self.weekday.is_some(),
            ) {
                (true, false, false, false) => Period(CalendarPeriodFieldSet::Y(
                    Y::medium().with_year_style(year_style),
                )),
                (false, true, false, false) => Period(CalendarPeriodFieldSet::M(
                    M::medium().with_length(length).with_alignment(alignment),
                )),
                (true, true, false, false) => Period(CalendarPeriodFieldSet::YM(
                    YM::medium()
                        .with_length(length)
                        .with_alignment(alignment)
                        .with_year_style(year_style),
                )),
                (false, false, true, false) => {
                    Date(DateFieldSet::D(D::short().with_alignment(alignment)))
                }
                (false, false, false, true) => {
                    Date(DateFieldSet::E(E::medium().with_length(length)))
                }
                (false, false, true, true) => Date(DateFieldSet::DE(
                    DE::medium().with_length(length).with_alignment(alignment),
                )),
                (false, true, true, false) => Date(DateFieldSet::MD(
                    MD::medium().with_length(length).with_alignment(alignment),
                )),
                (false, true, true, true) => Date(DateFieldSet::MDE(
                    MDE::medium().with_length(length).with_alignment(alignment),
                )),
                (true, true, true, false) => Date(DateFieldSet::YMD(
                    YMD::medium()
                        .with_length(length)
                        .with_alignment(alignment)
                        .with_year_style(year_style),
                )),
                (true, true, true, true) => Date(DateFieldSet::YMDE(
                    YMDE::medium()
                        .with_length(length)
                        .with_alignment(alignment)
                        .with_year_style(year_style),
                )),
                _ => return None,
            },
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct DateTimeOptions {
    date: Option<UiDateStyle>,
    time: Option<UiTimeStyle>,
    components: TimeComponents,
    date_components: DateComponents,
    zone: Option<Tz>,
    preferences: DateTimeFormatterPreferences,
    has_preferences: bool,
}

// Parse one bounded Unicode type, not a free-form locale fragment. In
// particular, a two-character keyword cannot inject another preference.
fn preference_value(key: &str, value: &str) -> Option<DateTimeFormatterPreferences> {
    if value.is_empty()
        || value.len() > 32
        || !value.split('-').all(|part| {
            (3..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
    {
        return None;
    }
    let locale = format!("und-u-{key}-{value}");
    let locale = normalize_unicode_locale(&locale)?.parse::<Locale>().ok()?;
    DateTimeFormatterPreferences::from_locale_strict(&locale).ok()
}

fn parse_styles(
    named: &FluentArgs,
    inherited: Option<&DateTimeOptions>,
) -> Option<DateTimeOptions> {
    let DateTimeOptions {
        mut date,
        mut time,
        mut components,
        mut date_components,
        mut zone,
        mut preferences,
        mut has_preferences,
    } = inherited.cloned().unwrap_or_default();
    for (key, value) in named.iter() {
        if key == "fractionalSecondDigits" {
            components.fraction = Some(bounded_integer(value, 1, 3)?);
            continue;
        }
        let FluentValue::String(value) = value else {
            return None;
        };
        match key {
            "dateStyle" => {
                date = Some(match value.as_ref() {
                    "short" => UiDateStyle::Short,
                    "medium" => UiDateStyle::Medium,
                    "long" => UiDateStyle::Long,
                    "full" => UiDateStyle::Full,
                    _ => return None,
                })
            }
            "timeStyle" => {
                time = Some(match value.as_ref() {
                    "short" => UiTimeStyle::Short,
                    "medium" => UiTimeStyle::Medium,
                    _ => return None,
                })
            }
            "hour" => {
                components.hour = Some(match value.as_ref() {
                    "numeric" => false,
                    "2-digit" => true,
                    _ => return None,
                })
            }
            "minute" if value.as_ref() == "2-digit" => components.minute = true,
            "second" if value.as_ref() == "2-digit" => components.second = true,
            "year" if value.as_ref() == "numeric" => date_components.year = true,
            "month" => {
                date_components.month = Some(match value.as_ref() {
                    "numeric" => MonthWidth::Numeric,
                    "2-digit" => MonthWidth::TwoDigit,
                    "short" => MonthWidth::Short,
                    "long" => MonthWidth::Long,
                    _ => return None,
                })
            }
            "day" => {
                date_components.day = Some(match value.as_ref() {
                    "numeric" => false,
                    "2-digit" => true,
                    _ => return None,
                })
            }
            "weekday" => {
                date_components.weekday = Some(match value.as_ref() {
                    "short" => false,
                    "long" => true,
                    _ => return None,
                })
            }
            "era" if value.as_ref() == "short" => date_components.era = true,
            "timeZoneName" => {
                components.zone_name = Some(match value.as_ref() {
                    "shortOffset" => ZoneNameStyle::ShortOffset,
                    "longOffset" => ZoneNameStyle::LongOffset,
                    "short" => ZoneNameStyle::SpecificShort,
                    "long" => ZoneNameStyle::SpecificLong,
                    "shortGeneric" => ZoneNameStyle::GenericShort,
                    "longGeneric" => ZoneNameStyle::GenericLong,
                    _ => return None,
                })
            }
            "timeZone" => zone = Some(parse_time_zone(value).ok()?),
            "calendar" => {
                preferences.calendar_algorithm =
                    Some(preference_value("ca", value)?.calendar_algorithm?);
                has_preferences = true;
            }
            "hourCycle" => {
                preferences.hour_cycle = Some(preference_value("hc", value)?.hour_cycle?);
                has_preferences = true;
            }
            "numberingSystem" => {
                preferences.numbering_system =
                    Some(preference_value("nu", value)?.numbering_system?);
                has_preferences = true;
            }
            _ => return None,
        }
    }
    if (!components.is_empty() || !date_components.is_empty())
        && (date.is_some()
            || time.is_some()
            || (!components.is_empty() && !date_components.is_empty()))
    {
        return None;
    }
    // Keep the implicit default out of the inherited options: an outer
    // time-only call must not accidentally inherit an authored date style.
    Some(DateTimeOptions {
        date,
        time,
        components,
        date_components,
        zone,
        preferences,
        has_preferences,
    })
}

// Keep the temporal value separate from its localized representation.
// The payload is bounded: calendar fields, a UTC instant, and fixed options.
#[derive(Clone, Debug, PartialEq)]
enum DateTimeInput {
    Civil(NaiveDate, Option<NaiveDateTime>),
    Instant(ChronoDateTime<Utc>),
}

// The strict ISO parser validates the entire string separately. This helper
// only distinguishes an explicit instant from civil fields.
fn has_explicit_offset(value: &str) -> bool {
    value
        .get(19..)
        .is_some_and(|suffix| suffix.ends_with('Z') || suffix.contains('+') || suffix.contains('-'))
}

impl DateTimeInput {
    fn from_fluent(value: &FluentValue<'_>) -> Option<Self> {
        match value {
            FluentValue::Custom(value) => {
                let inner = value.as_ref().as_any().downcast_ref::<DateTimeValue>()?;
                Some(inner.input.clone())
            }
            FluentValue::String(value) => {
                let (date, time) = resolve_unzoned_datetime(value).ok()?;
                if has_explicit_offset(value) {
                    Some(Self::Instant(time?.and_utc()))
                } else {
                    Some(Self::Civil(date, time))
                }
            }
            FluentValue::Number(number) if is_safe_fluent_number(number) => {
                let millis = unix_millis_from_number(number.value)?;
                Some(Self::Instant(ChronoDateTime::from_timestamp_millis(
                    millis,
                )?))
            }
            _ => None,
        }
    }

    // Fluent shares the Next civil/instant contract. Resolving a local wall
    // time in an IANA zone remains an explicit direct Rust API operation.
    fn in_zone(self, zone: Option<Tz>) -> Option<Self> {
        match (self, zone) {
            (Self::Civil(..), Some(_)) => None,
            (input, _) => Some(input),
        }
    }

    fn format(
        &self,
        formatter: &UiDateTimeFormatter,
        zone: Option<Tz>,
    ) -> Result<String, DateTimeFormatError> {
        match self {
            Self::Civil(date, time) => formatter.format_parts(*date, *time),
            Self::Instant(instant) => {
                let zone = zone.unwrap_or(chrono_tz::UTC);
                let local = convert_instant(*instant, zone)?;
                // Derive the offset from the original instant, not the local
                // wall time (which can be ambiguous during a DST overlap).
                let seconds = instant
                    .with_timezone(&zone)
                    .offset()
                    .fix()
                    .local_minus_utc();
                let zone = UtcOffset::try_from_seconds(seconds)
                    .ok()
                    .map(|offset| (zone, offset));
                formatter.format_parts_with_zone(local.date(), Some(local), zone)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct DateTimeValue {
    input: DateTimeInput,
    options: DateTimeOptions,
    display: String,
}

impl FluentType for DateTimeValue {
    fn duplicate(&self) -> Box<dyn FluentType + Send> {
        Box::new(self.clone())
    }

    fn as_string(&self, _: &intl_memoizer::IntlLangMemoizer) -> Cow<'static, str> {
        Cow::Owned(self.display.clone())
    }

    fn as_string_threadsafe(
        &self,
        _: &intl_memoizer::concurrent::IntlLangMemoizer,
    ) -> Cow<'static, str> {
        Cow::Owned(self.display.clone())
    }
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

const MAX_PREFERENCE_FORMATTERS: usize = 64;
type FormatterCell = OnceLock<Result<UiDateTimeFormatter, DateTimeFormatError>>;
type PreferenceKey = (
    DateTimeFormatterPreferences,
    usize,
    TimeComponents,
    DateComponents,
);

/// Lazily constructed style cache per bundle. Explicit catalog preferences
/// share a bounded secondary cache; excess combinations are not retained.
pub(crate) struct DateTimeCache {
    locale: String,
    formatters: [FormatterCell; 15],
    preference_formatters: Mutex<HashMap<PreferenceKey, Arc<FormatterCell>>>,
}

impl DateTimeCache {
    pub(crate) fn new(locale: &str) -> Self {
        Self {
            locale: locale.to_string(),
            formatters: std::array::from_fn(|_| OnceLock::new()),
            preference_formatters: Mutex::new(HashMap::new()),
        }
    }

    fn preference_formatter(
        &self,
        options: &DateTimeOptions,
    ) -> Option<(DateTimeFormatterPreferences, Arc<FormatterCell>)> {
        let locale = normalize_unicode_locale(&self.locale)?
            .parse::<Locale>()
            .ok()?;
        let mut preferences = DateTimeFormatterPreferences::from_locale_strict(&locale).ok()?;
        // Override only the explicit keys. The source catalog language and
        // other locale preferences remain intact.
        if options.preferences.calendar_algorithm.is_some() {
            preferences.calendar_algorithm = options.preferences.calendar_algorithm;
        }
        if options.preferences.hour_cycle.is_some() {
            preferences.hour_cycle = options.preferences.hour_cycle;
        }
        if options.preferences.numbering_system.is_some() {
            preferences.numbering_system = options.preferences.numbering_system;
        }
        let key = (
            preferences,
            style_index(options.date, options.time),
            options.components,
            options.date_components,
        );
        let mut cache = self.preference_formatters.lock().ok()?;
        if let Some(cell) = cache.get(&key) {
            return Some((preferences, Arc::clone(cell)));
        }
        let cell = Arc::new(OnceLock::new());
        if cache.len() < MAX_PREFERENCE_FORMATTERS {
            cache.insert(key, Arc::clone(&cell));
        }
        Some((preferences, cell))
    }

    pub(crate) fn format<'a>(
        &self,
        positional: &[FluentValue<'a>],
        named: &FluentArgs,
    ) -> FluentValue<'a> {
        let result = (|| {
            let [value] = positional else { return None };
            let inherited = match value {
                FluentValue::Custom(value) => Some(
                    &value
                        .as_ref()
                        .as_any()
                        .downcast_ref::<DateTimeValue>()?
                        .options,
                ),
                _ => None,
            };
            let options = parse_styles(named, inherited)?;
            let mut effective = options.clone();
            if effective.date.is_none()
                && effective.time.is_none()
                && effective.components.is_empty()
                && effective.date_components.is_empty()
            {
                effective.date = Some(UiDateStyle::Medium);
            }
            let DateTimeOptions {
                date, time, zone, ..
            } = effective;
            let input = DateTimeInput::from_fluent(value)?.in_zone(zone)?;
            if effective.components.zone_name.is_some()
                && matches!(&input, DateTimeInput::Civil(..))
            {
                return None;
            }
            // Keep the existing lock-free default path. The preference cache
            // lock is released before any ICU construction or formatting.
            let preferred;
            let formatter = if effective.has_preferences
                || !effective.components.is_empty()
                || !effective.date_components.is_empty()
            {
                let (preferences, cell) = self.preference_formatter(&effective)?;
                preferred = cell;
                preferred.get_or_init(|| {
                    if !effective.date_components.is_empty() {
                        UiDateTimeFormatter::from_date_components(
                            preferences,
                            effective.date_components,
                        )
                    } else if !effective.components.is_empty() {
                        UiDateTimeFormatter::from_components(preferences, effective.components)
                    } else {
                        UiDateTimeFormatter::from_preferences(preferences, date, time)
                    }
                })
            } else {
                self.formatters
                    .get(style_index(date, time))?
                    .get_or_init(|| UiDateTimeFormatter::new(&self.locale, date, time))
            }
            .as_ref()
            .ok()?;
            let display = input.format(formatter, zone).ok()?;
            Some(DateTimeValue {
                input,
                options,
                display,
            })
        })();
        match result {
            Some(value) => FluentValue::Custom(Box::new(value)),
            None => {
                mark_format_failure(FormattingFailure::DateTime);
                FluentValue::Error
            }
        }
    }
}

// Both the AST admission path and the runtime callback accept integral
// milliseconds, including decimal spellings with only trailing zeroes.
fn unix_millis_from_number(value: f64) -> Option<i64> {
    if !value.is_finite() || value.fract() != 0.0 {
        return None;
    }
    value.to_string().parse().ok()
}

pub(crate) fn valid_datetime_call(arguments: &ast::CallArguments<&str>) -> bool {
    if arguments.positional.len() != 1 {
        return false;
    }
    let mut named = FluentArgs::new();
    for argument in &arguments.named {
        match &argument.value {
            ast::InlineExpression::StringLiteral { value } => {
                named.set(argument.name.name, unescape_unicode_to_string(value));
            }
            ast::InlineExpression::NumberLiteral { value }
                if argument.name.name == "fractionalSecondDigits"
                    && valid_number_literal(value) =>
            {
                named.set(argument.name.name, FluentValue::try_number(value));
            }
            _ => return false,
        }
    }
    let Some(options) = parse_styles(&named, None) else {
        return false;
    };
    // An outer DATETIME may supply only an override. Its complete inherited
    // component set is validated when the typed inner value is resolved.
    if ((!options.components.is_empty() && options.components.field_set().is_none())
        || (!options.date_components.is_empty() && options.date_components.field_set().is_none()))
        && !matches!(arguments.positional.first(), Some(ast::InlineExpression::FunctionReference { id, .. }) if id.name == "DATETIME")
    {
        return false;
    }
    match arguments.positional.first() {
        Some(ast::InlineExpression::StringLiteral { value }) => {
            let value = unescape_unicode_to_string(value);
            if options.components.zone_name.is_some() && !has_explicit_offset(&value) {
                return false;
            }
            match options.zone {
                Some(zone) => {
                    has_explicit_offset(&value) && resolve_zoned_datetime(&value, zone).is_ok()
                }
                None => resolve_unzoned_datetime(&value).is_ok_and(|(_, time)| {
                    (options.time.is_none() && options.components.is_empty()) || time.is_some()
                }),
            }
        }
        Some(ast::InlineExpression::NumberLiteral { value }) => {
            valid_number_literal(value)
                && value
                    .parse::<f64>()
                    .ok()
                    .and_then(unix_millis_from_number)
                    .is_some_and(|millis| {
                        resolve_zoned_millis(millis, options.zone.unwrap_or(chrono_tz::UTC)).is_ok()
                    })
        }
        _ => true,
    }
}
