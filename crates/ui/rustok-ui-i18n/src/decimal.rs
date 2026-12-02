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

use icu_decimal::DecimalFormatter;
use icu_decimal::input::Decimal;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_locale::Locale;

use crate::normalize_unicode_locale;

/// Maximum byte length of an exact decimal input, including sign and point.
pub const MAX_DECIMAL_INPUT_LEN: usize = 256;

/// Failure to construct or use the locale-aware decimal formatter.
///
/// The variants intentionally retain no raw input values: decimal strings may
/// contain sensitive business data, and locale strings may be untrusted.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecimalFormatError {
    /// The complete Unicode locale is invalid or exceeds the locale input bound.
    InvalidLocale,
    /// ICU4X could not construct a decimal formatter for the locale.
    FormatterUnavailable,
    /// The decimal exceeded the bounded exact-input length.
    InputTooLong { length: usize, max_len: usize },
    /// The input is not a signed base-ten decimal without an exponent.
    InvalidDecimal,
}

impl fmt::Display for DecimalFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLocale => f.write_str("Invalid decimal formatting locale"),
            Self::FormatterUnavailable => f.write_str("Decimal formatter is unavailable"),
            Self::InputTooLong { length, max_len } => write!(
                f,
                "Decimal input length {length} bytes exceeds the supported maximum of {max_len} bytes"
            ),
            Self::InvalidDecimal => f.write_str("Invalid exact decimal input"),
        }
    }
}

impl std::error::Error for DecimalFormatError {}

/// Reusable ICU4X decimal formatter bound to a complete Unicode locale.
///
/// This formats exact base-ten strings without converting through binary
/// floating point. It preserves decimal scale, honors supported numbering
/// system preferences, and leaves currency, rounding, and time-zone policy
/// with the domain/host. Construct once for repeated formatting in a UI scope.
///
/// The result is display text, not a numeric Fluent plural selector. Pass the
/// original count separately when a message needs both plural selection and
/// an exact localized display value.
pub struct UiDecimalFormatter {
    formatter: DecimalFormatter,
}

impl UiDecimalFormatter {
    /// Creates a formatter for a complete locale and an explicit grouping policy.
    pub fn new(locale: &str, use_grouping: bool) -> Result<Self, DecimalFormatError> {
        let locale = normalize_unicode_locale(locale)
            .and_then(|locale| locale.parse::<Locale>().ok())
            .ok_or(DecimalFormatError::InvalidLocale)?;
        let mut options = DecimalFormatterOptions::default();
        options.grouping_strategy = Some(if use_grouping {
            GroupingStrategy::Auto
        } else {
            GroupingStrategy::Never
        });
        let formatter = DecimalFormatter::try_new((&locale).into(), options)
            .map_err(|_| DecimalFormatError::FormatterUnavailable)?;
        Ok(Self { formatter })
    }

    /// Formats a bounded exact decimal, preserving its supplied fractional scale.
    ///
    /// Accepted input: ASCII digits, optional leading minus, and optional point
    /// followed by one or more digits. Exponents, whitespace, non-finite
    /// values, grouping separators and localized digits are rejected. Rejecting
    /// exponent notation also prevents a tiny input from expanding to a huge
    /// output. This method does not round or infer currency precision.
    pub fn format(&self, value: &str) -> Result<String, DecimalFormatError> {
        if value.len() > MAX_DECIMAL_INPUT_LEN {
            return Err(DecimalFormatError::InputTooLong {
                length: value.len(),
                max_len: MAX_DECIMAL_INPUT_LEN,
            });
        }
        if !is_exact_decimal(value) {
            return Err(DecimalFormatError::InvalidDecimal);
        }
        let decimal = Decimal::try_from_str(value)
            .map_err(|_| DecimalFormatError::InvalidDecimal)?;
        Ok(self.formatter.format_to_string(&decimal))
    }
}

fn is_exact_decimal(value: &str) -> bool {
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (integer, fraction) = match unsigned.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (unsigned, None),
    };
    !integer.is_empty()
        && integer.bytes().all(|digit| digit.is_ascii_digit())
        && fraction.is_none_or(|fraction| {
            !fraction.is_empty() && fraction.bytes().all(|digit| digit.is_ascii_digit())
        })
}
