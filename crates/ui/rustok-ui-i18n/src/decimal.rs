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

use fluent_bundle::types::number::{FluentNumber, FluentNumberStyle};
use fluent_bundle::{FluentArgs, FluentValue};
use fluent_syntax::ast;
use icu_decimal::DecimalFormatter;
use icu_decimal::input::Decimal;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_locale::Locale;
use intl_memoizer::{Memoizable, concurrent::IntlLangMemoizer};
use unic_langid::LanguageIdentifier;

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

// Fluent 0.16 stores numbers as f64, and intl_pluralrules stores the
// integer/fraction operands in u64. Limit the visible fraction to 19 digits:
// 10^19 and every 19-digit coefficient fit in u64, including zero padding.
const MAX_FLUENT_FRACTION_DIGITS: usize = 19;
const MAX_FLUENT_INTEGER_DIGITS: usize = 21;

pub(crate) fn is_safe_fluent_number(number: &FluentNumber) -> bool {
    let options = &number.options;
    if !number.value.is_finite()
        || number.value.abs() >= 18_446_744_073_709_551_616.0
        || options.style != FluentNumberStyle::Decimal
        || options.currency.is_some()
        || options.maximum_fraction_digits.is_some()
        || options.minimum_significant_digits.is_some()
        || options.maximum_significant_digits.is_some()
        || options.minimum_fraction_digits.is_some_and(|n| n > MAX_FLUENT_FRACTION_DIGITS)
        || options.minimum_integer_digits.is_some_and(|n| !(1..=MAX_FLUENT_INTEGER_DIGITS).contains(&n))
    {
        return false;
    }
    number.value.to_string().split_once('.').is_none_or(|(_, fraction)| {
        fraction.len() <= MAX_FLUENT_FRACTION_DIGITS
    })
}

pub(crate) fn checked_number<'a>(positional: &[FluentValue<'a>], named: &FluentArgs) -> FluentValue<'a> {
    if positional.len() != 1 {
        return FluentValue::Error;
    }
    let result = fluent_bundle::builtins::NUMBER(positional, named);
    match &result {
        FluentValue::Number(number) if is_safe_fluent_number(number) => result,
        _ => FluentValue::Error,
    }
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

pub(crate) fn format_fluent_value(value: &FluentValue<'_>, memoizer: &IntlLangMemoizer) -> Option<String> {
    let FluentValue::Number(number) = value else {
        return None;
    };
    // Never delegate unsafe values to Fluent's unchecked zero-padding code.
    // The high-level lookup and catalog ingestion report typed errors first.
    if !is_safe_fluent_number(number) {
        return Some("�".to_string());
    }
    let raw = number.value.to_string();
    let mut decimal = Decimal::try_from_str(&raw).ok()?;
    if let Some(minimum) = number.options.minimum_integer_digits {
        decimal.pad_start(i16::try_from(minimum).ok()?);
    }
    if let Some(minimum) = number.options.minimum_fraction_digits {
        let existing = raw.split_once('.').map_or(0, |(_, fraction)| fraction.len());
        decimal.pad_end(-i16::try_from(minimum.max(existing)).ok()?);
    }
    memoizer
        .with_try_get::<UiDecimalFormatter, _, _>(number.options.use_grouping, |formatter| {
            formatter.formatter.format_to_string(&decimal)
        })
        .ok()
}

fn valid_number_literal(raw: &str) -> bool {
    raw.parse::<FluentNumber>().is_ok_and(|number| is_safe_fluent_number(&number))
}

fn valid_number_call(arguments: &ast::CallArguments<&str>) -> bool {
    if arguments.positional.len() != 1
        || matches!(arguments.positional.first(), Some(ast::InlineExpression::StringLiteral { .. }))
    {
        return false;
    }
    arguments.named.iter().all(|argument| {
        match (argument.name.name, &argument.value) {
            ("type", ast::InlineExpression::StringLiteral { value }) => matches!(*value, "cardinal" | "ordinal"),
            ("style", ast::InlineExpression::StringLiteral { value }) => *value == "decimal",
            ("useGrouping", ast::InlineExpression::StringLiteral { value }) => matches!(*value, "true" | "false"),
            ("minimumIntegerDigits", ast::InlineExpression::NumberLiteral { value }) => value
                .parse::<usize>().is_ok_and(|n| (1..=MAX_FLUENT_INTEGER_DIGITS).contains(&n)),
            ("minimumFractionDigits", ast::InlineExpression::NumberLiteral { value }) => value
                .parse::<usize>().is_ok_and(|n| n <= MAX_FLUENT_FRACTION_DIGITS),
            _ => false,
        }
    })
}

/// Check numeric literals and NUMBER options before they can enter Fluent's
/// unchecked plural operand conversion, including nested selects and terms.
pub(crate) fn pattern_has_invalid_number(pattern: &ast::Pattern<&str>) -> bool {
    enum Pending<'a, 's> {
        Pattern(&'a ast::Pattern<&'s str>),
        Expression(&'a ast::Expression<&'s str>),
        Inline(&'a ast::InlineExpression<&'s str>),
    }
    let mut pending = vec![Pending::Pattern(pattern)];
    while let Some(next) = pending.pop() {
        match next {
            Pending::Pattern(pattern) => {
                for element in &pattern.elements {
                    if let ast::PatternElement::Placeable { expression } = element {
                        pending.push(Pending::Expression(expression));
                    }
                }
            }
            Pending::Expression(ast::Expression::Inline(inline)) => pending.push(Pending::Inline(inline)),
            Pending::Expression(ast::Expression::Select { selector, variants }) => {
                pending.push(Pending::Inline(selector));
                for variant in variants {
                    if let ast::VariantKey::NumberLiteral { value } = &variant.key
                        && !valid_number_literal(value)
                    {
                        return true;
                    }
                    pending.push(Pending::Pattern(&variant.value));
                }
            }
            Pending::Inline(ast::InlineExpression::NumberLiteral { value }) => {
                if !valid_number_literal(value) {
                    return true;
                }
            }
            Pending::Inline(ast::InlineExpression::Placeable { expression }) => {
                pending.push(Pending::Expression(expression));
            }
            Pending::Inline(ast::InlineExpression::FunctionReference { id, arguments }) => {
                if id.name == crate::bundle::NUMBER_FUNCTION && !valid_number_call(arguments) {
                    return true;
                }
                pending.extend(arguments.positional.iter().map(Pending::Inline));
                pending.extend(arguments.named.iter().map(|argument| Pending::Inline(&argument.value)));
            }
            Pending::Inline(ast::InlineExpression::TermReference { arguments: Some(arguments), .. }) => {
                pending.extend(arguments.positional.iter().map(Pending::Inline));
                pending.extend(arguments.named.iter().map(|argument| Pending::Inline(&argument.value)));
            }
            Pending::Inline(_) => {}
        }
    }
    false
}
