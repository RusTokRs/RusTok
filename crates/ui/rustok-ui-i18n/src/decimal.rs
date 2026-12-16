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

use fixed_decimal::{SignedRoundingMode, UnsignedRoundingMode};
use fluent_bundle::types::{FluentNumber, FluentNumberCurrencyDisplayStyle, FluentNumberStyle};
use fluent_bundle::{FluentArgs, FluentValue};
use fluent_syntax::{ast, unicode::unescape_unicode_to_string};
use icu_decimal::DecimalFormatter;
use icu_decimal::input::Decimal;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_locale::Locale;
use intl_memoizer::{Memoizable, concurrent::IntlLangMemoizer};
use unic_langid::LanguageIdentifier;

use crate::dimension::{DimensionCache, dimension_style, valid_dimension_call};
use crate::formatting::{FormattingFailure, mark_format_failure};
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
    /// The currency code is not exactly three uppercase ASCII letters.
    InvalidCurrencyCode,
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
            Self::InvalidCurrencyCode => f.write_str("Invalid currency display code"),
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
        let decimal = parse_exact_decimal(value)?;
        Ok(self.formatter.format_to_string(&decimal))
    }
}

// One exact input boundary for decimal, percent and currency display.
pub(crate) fn parse_exact_decimal(value: &str) -> Result<Decimal, DecimalFormatError> {
    if value.len() > MAX_DECIMAL_INPUT_LEN {
        return Err(DecimalFormatError::InputTooLong {
            length: value.len(),
            max_len: MAX_DECIMAL_INPUT_LEN,
        });
    }
    if !is_exact_decimal(value) {
        return Err(DecimalFormatError::InvalidDecimal);
    }
    Decimal::try_from_str(value).map_err(|_| DecimalFormatError::InvalidDecimal)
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

// Fluent 0.16 stores numbers as f64, and intl_pluralrules stores the
// integer/fraction operands in u64. Limit the visible fraction to 19 digits:
// 10^19 and every 19-digit coefficient fit in u64, including zero padding.
pub(crate) const MAX_FLUENT_FRACTION_DIGITS: usize = 19;
// The first magnitude outside the u64 operand range is exactly representable in f64.
const FLUENT_INTEGER_LIMIT: f64 = (1_u128 << u64::BITS) as f64;
const MAX_FLUENT_INTEGER_DIGITS: usize = 21;
const MAX_FLUENT_SIGNIFICANT_DIGITS: usize = 21;
// Decimal NUMBER shares the ECMAScript safe-integer boundary with next-fluent.
// Raw Fluent interpolation and exact display strings have their own contracts.
const MAX_SHARED_NUMBER_INTEGER: f64 = 9_007_199_254_740_991.0;

pub(crate) fn is_shared_number_operand(number: &FluentNumber) -> bool {
    number.value.abs() <= MAX_SHARED_NUMBER_INTEGER && is_safe_fluent_number(number)
}

pub(crate) fn is_safe_fluent_number(number: &FluentNumber) -> bool {
    let options = &number.options;
    if !number.value.is_finite()
        || number.value.abs() >= FLUENT_INTEGER_LIMIT
        || options.style != FluentNumberStyle::Decimal
        || options.currency.is_some()
        || options.currency_display != FluentNumberCurrencyDisplayStyle::Symbol
        || options.maximum_fraction_digits.is_some()
        || options.minimum_significant_digits.is_some()
        || options.maximum_significant_digits.is_some()
        || options
            .minimum_fraction_digits
            .is_some_and(|n| n > MAX_FLUENT_FRACTION_DIGITS)
        || options
            .minimum_integer_digits
            .is_some_and(|n| !(1..=MAX_FLUENT_INTEGER_DIGITS).contains(&n))
    {
        return false;
    }
    let rendered = number.value.to_string();
    // Above 2^53 a shortest round-trip decimal can differ from the exact
    // integer stored in f64. Accept only values whose display and numeric
    // selector denote that same integer. Fractional floats retain the
    // existing shortest-decimal representation contract.
    if number.value.abs() >= 9_007_199_254_740_992.0 && rendered != format!("{:.0}", number.value) {
        return false;
    }
    rendered
        .split_once('.')
        .is_none_or(|(_, fraction)| fraction.len() <= MAX_FLUENT_FRACTION_DIGITS)
}

pub(crate) fn checked_number<'a>(
    dimensions: &DimensionCache,
    positional: &[FluentValue<'a>],
    named: &FluentArgs,
) -> FluentValue<'a> {
    if dimension_style(named) {
        return dimensions.format(positional, named, None);
    }
    let [FluentValue::Number(input)] = positional else {
        mark_format_failure(FormattingFailure::Number);
        return FluentValue::Error;
    };
    if !is_shared_number_operand(input) || !valid_number_options(named) {
        mark_format_failure(FormattingFailure::Number);
        return FluentValue::Error;
    }
    let FluentValue::Number(mut number) = fluent_bundle::builtins::NUMBER(positional, named) else {
        mark_format_failure(FormattingFailure::Number);
        return FluentValue::Error;
    };
    // Fluent's upstream merge only recognizes string grouping flags. Accept
    // the numeric boolean spellings used by next-fluent as well, after the
    // shared admission/runtime option validator has checked their range.
    if let Some(grouping) = named
        .get("useGrouping")
        .and_then(|value| bounded_integer(value, 0, 1))
    {
        number.options.use_grouping = grouping == 1;
    }
    // A minimum is a padding floor, not a request to erase scale already
    // present on a literal or nested NUMBER. Only a maximum (or significant
    // precision) may lower inherited fractional precision.
    if named.get("minimumFractionDigits").is_some() {
        let inherited = input.options.minimum_fraction_digits.unwrap_or(0);
        let minimum = number.options.minimum_fraction_digits.unwrap_or(0);
        let maximum = number
            .options
            .maximum_fraction_digits
            .unwrap_or(MAX_FLUENT_FRACTION_DIGITS);
        number.options.minimum_fraction_digits = Some(minimum.max(inherited.min(maximum)));
    }
    match normalize_number(number, named) {
        Some(number) => FluentValue::Number(number),
        None => {
            mark_format_failure(FormattingFailure::Number);
            FluentValue::Error
        }
    }
}

pub(crate) fn round_half_expand(decimal: &mut Decimal, position: i16) {
    decimal.round_with_mode(
        position,
        SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand),
    );
}

// NUMBER must return a numeric value (not preformatted text) for Fluent's
// plural selector. Apply rounding once, and lower the visible scale to the
// one option Fluent actually uses when constructing plural operands.
fn normalize_number(mut number: FluentNumber, named: &FluentArgs) -> Option<FluentNumber> {
    let opts = &mut number.options;
    let significant =
        opts.minimum_significant_digits.is_some() || opts.maximum_significant_digits.is_some();
    if !significant && opts.maximum_fraction_digits.is_none() {
        return is_shared_number_operand(&number).then_some(number);
    }

    let mut decimal = Decimal::try_from_str(&number.value.to_string()).ok()?;
    let original_sign = decimal.sign;
    let minimum_fraction = if significant {
        let minimum = i16::try_from(opts.minimum_significant_digits.unwrap_or(1)).ok()?;
        let maximum = i16::try_from(
            opts.maximum_significant_digits
                .unwrap_or(MAX_FLUENT_SIGNIFICANT_DIGITS),
        )
        .ok()?;
        let position = decimal.nonzero_magnitude_start() - maximum + 1;
        round_half_expand(&mut decimal, position);
        decimal.trim_end();
        // Rounding can carry into a new most-significant digit (9.99 -> 10).
        // Recompute the magnitude before applying minimum significant digits.
        usize::try_from((minimum - 1 - decimal.nonzero_magnitude_start()).max(0)).ok()?
    } else {
        let maximum = opts.maximum_fraction_digits?;
        // A source literal or nested NUMBER may have its own visible scale.
        // An explicit maximum may reduce that inherited scale, but never an
        // explicit, contradictory minimum in the same call.
        let inherited_minimum = opts.minimum_fraction_digits.unwrap_or(0);
        let minimum = if named.get("minimumFractionDigits").is_some() {
            inherited_minimum
        } else {
            inherited_minimum.min(maximum)
        };
        round_half_expand(&mut decimal, -i16::try_from(maximum).ok()?);
        decimal.trim_end();
        minimum
    };

    let visible_fraction = usize::try_from(-(*decimal.magnitude_range().start()).min(0))
        .ok()?
        .max(minimum_fraction);
    if visible_fraction > MAX_FLUENT_FRACTION_DIGITS {
        return None;
    }

    // Fluent still represents the selector as f64. Refuse a rounded decimal
    // that would change value on that conversion; use the exact formatter for
    // quantities beyond Fluent's representable range.
    // Intl's default signDisplay preserves negative zero, including when a
    // negative magnitude rounds to zero. Keep the sign independently of the
    // decimal rounding operation; exact and plural matching use the magnitude.
    decimal.sign = original_sign;
    let canonical = decimal.to_string();
    number.value = canonical.parse::<f64>().ok()?;
    if number.value.to_string() != canonical {
        return None;
    }
    opts.maximum_fraction_digits = None;
    opts.minimum_significant_digits = None;
    opts.maximum_significant_digits = None;
    opts.minimum_fraction_digits = (visible_fraction != 0).then_some(visible_fraction);

    is_shared_number_operand(&number).then_some(number)
}

pub(crate) fn bounded_integer(value: &FluentValue<'_>, min: usize, max: usize) -> Option<usize> {
    let FluentValue::Number(number) = value else {
        return None;
    };
    let raw = number.value;
    if !raw.is_finite() || raw.fract() != 0.0 {
        return None;
    }
    // Signed zero is numerically zero, including in authored FTL literals.
    // Parse other integers rather than relying on saturating float casts.
    let integer = if raw == 0.0 {
        0
    } else {
        raw.to_string().parse::<usize>().ok()?
    };
    (min..=max).contains(&integer).then_some(integer)
}

fn valid_number_options(named: &FluentArgs) -> bool {
    let mut min_fraction = None;
    let mut max_fraction = None;
    let mut min_significant = None;
    let mut max_significant = None;
    for (key, value) in named.iter() {
        match (key, value) {
            ("type", FluentValue::String(value))
                if matches!(value.as_ref(), "cardinal" | "ordinal") => {}
            ("style", FluentValue::String(value)) if value.as_ref() == "decimal" => {}
            ("useGrouping", FluentValue::String(value))
                if matches!(value.as_ref(), "true" | "false") => {}
            ("useGrouping", value) if bounded_integer(value, 0, 1).is_some() => {}
            ("minimumIntegerDigits", value)
                if bounded_integer(value, 1, MAX_FLUENT_INTEGER_DIGITS).is_some() => {}
            ("minimumFractionDigits", value) => {
                min_fraction = bounded_integer(value, 0, MAX_FLUENT_FRACTION_DIGITS);
                if min_fraction.is_none() {
                    return false;
                }
            }
            ("maximumFractionDigits", value) => {
                max_fraction = bounded_integer(value, 0, MAX_FLUENT_FRACTION_DIGITS);
                if max_fraction.is_none() {
                    return false;
                }
            }
            ("minimumSignificantDigits", value) => {
                min_significant = bounded_integer(value, 1, MAX_FLUENT_SIGNIFICANT_DIGITS);
                if min_significant.is_none() {
                    return false;
                }
            }
            ("maximumSignificantDigits", value) => {
                max_significant = bounded_integer(value, 1, MAX_FLUENT_SIGNIFICANT_DIGITS);
                if max_significant.is_none() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    if (min_fraction.is_some() || max_fraction.is_some())
        && (min_significant.is_some() || max_significant.is_some())
    {
        return false;
    }
    min_fraction
        .zip(max_fraction)
        .is_none_or(|(min, max)| min <= max)
        && min_significant
            .zip(max_significant)
            .is_none_or(|(min, max)| min <= max)
}

// Fluent's memoizer is already scoped to the source catalog locale. There
// are exactly two cache keys (grouped/ungrouped), never request-derived keys.
impl Memoizable for UiDecimalFormatter {
    type Args = bool;
    type Error = DecimalFormatError;

    fn construct(locale: LanguageIdentifier, use_grouping: bool) -> Result<Self, Self::Error> {
        Self::new(&locale.to_string(), use_grouping)
    }
}

pub(crate) fn format_fluent_value(
    value: &FluentValue<'_>,
    memoizer: &IntlLangMemoizer,
) -> Option<String> {
    let FluentValue::Number(number) = value else {
        return None;
    };
    // Never delegate a failed numeric conversion to Fluent's unchecked
    // zero-padding path or silently fall back to nonlocalized output.
    let format = || {
        if !is_safe_fluent_number(number) {
            return None;
        }
        let raw = number.value.to_string();
        let mut decimal = Decimal::try_from_str(&raw).ok()?;
        if let Some(minimum) = number.options.minimum_integer_digits {
            decimal.pad_start(i16::try_from(minimum).ok()?);
        }
        if let Some(minimum) = number.options.minimum_fraction_digits {
            let existing = raw
                .split_once('.')
                .map_or(0, |(_, fraction)| fraction.len());
            decimal.pad_end(-i16::try_from(minimum.max(existing)).ok()?);
        }
        memoizer
            .with_try_get::<UiDecimalFormatter, _, _>(number.options.use_grouping, |formatter| {
                formatter.formatter.format_to_string(&decimal)
            })
            .ok()
    };
    Some(format().unwrap_or_else(|| {
        mark_format_failure(FormattingFailure::Number);
        "�".to_string()
    }))
}

pub(crate) fn valid_number_literal(raw: &str) -> bool {
    if raw.len() > MAX_DECIMAL_INPUT_LEN || !is_exact_decimal(raw) {
        return false;
    }
    let Ok(number) = raw.parse::<FluentNumber>() else {
        return false;
    };
    if !is_safe_fluent_number(&number) {
        return false;
    }

    // Fluent parses literals through f64 before plural matching or formatting.
    // Reject changes in their decimal value, while retaining authored scale
    // (e.g. 1.00) in Fluent's minimum_fraction_digits option.
    fn decimal_parts(value: &str) -> (bool, &str, &str) {
        let negative = value.starts_with('-');
        let unsigned = value.strip_prefix('-').unwrap_or(value);
        let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        (
            negative,
            integer.trim_start_matches('0'),
            fraction.trim_end_matches('0'),
        )
    }

    decimal_parts(raw) == decimal_parts(&number.value.to_string())
}

pub(crate) fn valid_number_call(
    arguments: &ast::CallArguments<&str>,
    implicit_style: Option<&str>,
) -> bool {
    let [positional] = arguments.positional.as_slice() else {
        return false;
    };
    // Share runtime option validation with the FTL admission path. Named
    // arguments in this supported subset must be literal strings or numbers.
    let mut named = FluentArgs::new();
    for argument in &arguments.named {
        let value = match &argument.value {
            ast::InlineExpression::StringLiteral { value } => {
                unescape_unicode_to_string(value).into()
            }
            ast::InlineExpression::NumberLiteral { value } => FluentValue::try_number(value),
            _ => return false,
        };
        named.set(argument.name.name, value);
    }
    if implicit_style.is_some() || dimension_style(&named) {
        return valid_dimension_call(positional, &named, implicit_style);
    }
    let valid_operand = match positional {
        ast::InlineExpression::StringLiteral { .. } => false,
        ast::InlineExpression::NumberLiteral { value } => {
            valid_number_literal(value)
                && value
                    .parse::<FluentNumber>()
                    .is_ok_and(|number| is_shared_number_operand(&number))
        }
        _ => true,
    };
    valid_operand && valid_number_options(&named)
}
