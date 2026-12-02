/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::cell::Cell;
use std::fmt;

use fixed_decimal::{SignedRoundingMode, UnsignedRoundingMode};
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
const MAX_FLUENT_SIGNIFICANT_DIGITS: usize = 21;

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

// Fluent 0.16 does not record a resolver error when a registered function
// returns FluentValue::Error, and formatter callbacks cannot return errors.
// Associate a failure bit with the current synchronous facade lookup only;
// nested lookups and unwinding restore the previous scope.
thread_local! {
    static NUMBER_FAILURE: Cell<Option<bool>> = const { Cell::new(None) };
}

fn mark_number_failure() {
    NUMBER_FAILURE.with(|failure| {
        if failure.get().is_some() {
            failure.set(Some(true));
        }
    });
}

pub(crate) fn with_number_failure<T>(format: impl FnOnce() -> T) -> (T, bool) {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            NUMBER_FAILURE.with(|failure| failure.set(self.0));
        }
    }
    let _restore = Restore(NUMBER_FAILURE.with(|failure| failure.replace(Some(false))));
    let result = format();
    let failed = NUMBER_FAILURE.with(|failure| failure.get() == Some(true));
    (result, failed)
}

pub(crate) fn checked_number<'a>(
    positional: &[FluentValue<'a>],
    named: &FluentArgs,
) -> FluentValue<'a> {
    let [FluentValue::Number(input)] = positional else {
        mark_number_failure();
        return FluentValue::Error;
    };
    if !is_safe_fluent_number(input) || !valid_number_options(named) {
        mark_number_failure();
        return FluentValue::Error;
    }
    let FluentValue::Number(number) = fluent_bundle::builtins::NUMBER(positional, named) else {
        mark_number_failure();
        return FluentValue::Error;
    };
    match normalize_number(number, named) {
        Some(number) => FluentValue::Number(number),
        None => {
            mark_number_failure();
            FluentValue::Error
        }
    }
}

fn round_half_expand(decimal: &mut Decimal, position: i16) {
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
    let significant = opts.minimum_significant_digits.is_some()
        || opts.maximum_significant_digits.is_some();
    if !significant && opts.maximum_fraction_digits.is_none() {
        return is_safe_fluent_number(&number).then_some(number);
    }

    let mut decimal = Decimal::try_from_str(&number.value.to_string()).ok()?;
    let minimum_fraction = if significant {
        let minimum = i16::try_from(opts.minimum_significant_digits.unwrap_or(1)).ok()?;
        let maximum = i16::try_from(
            opts.maximum_significant_digits.unwrap_or(MAX_FLUENT_SIGNIFICANT_DIGITS),
        ).ok()?;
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
        let minimum = if named.get("minimumFractionDigits").is_some() {
            opts.minimum_fraction_digits.unwrap_or(0)
        } else {
            0
        };
        round_half_expand(&mut decimal, -i16::try_from(maximum).ok()?);
        decimal.trim_end();
        minimum
    };

    let visible_fraction = usize::try_from(-(*decimal.magnitude_range().start()).min(0)).ok()?
        .max(minimum_fraction);
    if visible_fraction > MAX_FLUENT_FRACTION_DIGITS {
        return None;
    }

    // Fluent still represents the selector as f64. Refuse a rounded decimal
    // that would change value on that conversion; use the exact formatter for
    // quantities beyond Fluent's representable range.
    let canonical = decimal.to_string();
    number.value = canonical.parse::<f64>().ok()?;
    if number.value.to_string() != canonical {
        return None;
    }
    opts.maximum_fraction_digits = None;
    opts.minimum_significant_digits = None;
    opts.maximum_significant_digits = None;
    opts.minimum_fraction_digits = (visible_fraction != 0).then_some(visible_fraction);

    is_safe_fluent_number(&number).then_some(number)
}

fn bounded_integer(value: &FluentValue<'_>, min: usize, max: usize) -> Option<usize> {
    let FluentValue::Number(number) = value else {
        return None;
    };
    let raw = number.value;
    if !raw.is_finite() || raw.fract() != 0.0 {
        return None;
    }
    // Parse the small integer rather than relying on saturating float casts.
    let integer = raw.to_string().parse::<usize>().ok()?;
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
            ("minimumIntegerDigits", value)
                if bounded_integer(value, 1, MAX_FLUENT_INTEGER_DIGITS).is_some() => {}
            ("minimumFractionDigits", value) => {
                min_fraction = bounded_integer(value, 0, MAX_FLUENT_FRACTION_DIGITS);
                if min_fraction.is_none() { return false; }
            }
            ("maximumFractionDigits", value) => {
                max_fraction = bounded_integer(value, 0, MAX_FLUENT_FRACTION_DIGITS);
                if max_fraction.is_none() { return false; }
            }
            ("minimumSignificantDigits", value) => {
                min_significant = bounded_integer(value, 1, MAX_FLUENT_SIGNIFICANT_DIGITS);
                if min_significant.is_none() { return false; }
            }
            ("maximumSignificantDigits", value) => {
                max_significant = bounded_integer(value, 1, MAX_FLUENT_SIGNIFICANT_DIGITS);
                if max_significant.is_none() { return false; }
            }
            _ => return false,
        }
    }
    if (min_fraction.is_some() || max_fraction.is_some())
        && (min_significant.is_some() || max_significant.is_some())
    {
        return false;
    }
    min_fraction.zip(max_fraction).is_none_or(|(min, max)| min <= max)
        && min_significant.zip(max_significant).is_none_or(|(min, max)| min <= max)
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
            let existing = raw.split_once('.').map_or(0, |(_, fraction)| fraction.len());
            decimal.pad_end(-i16::try_from(minimum.max(existing)).ok()?);
        }
        memoizer
            .with_try_get::<UiDecimalFormatter, _, _>(number.options.use_grouping, |formatter| {
                formatter.formatter.format_to_string(&decimal)
            })
            .ok()
    };
    Some(format().unwrap_or_else(|| {
        mark_number_failure();
        "�".to_string()
    }))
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
    // Share runtime option validation with the FTL admission path. Named
    // arguments in this supported subset must be literal strings or numbers.
    let mut named = FluentArgs::new();
    for argument in &arguments.named {
        let value = match &argument.value {
            ast::InlineExpression::StringLiteral { value } => FluentValue::from(*value),
            ast::InlineExpression::NumberLiteral { value } => FluentValue::try_number(value),
            _ => return false,
        };
        named.set(argument.name.name, value);
    }
    valid_number_options(&named)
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
