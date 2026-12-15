/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Exact localized percentage and currency display.
//!
//! Keep the experimental ICU4X API private. This module owns presentation
//! only: it never chooses a currency, rounds money or converts minor units.

use std::sync::OnceLock;

use fixed_decimal::{Sign, SignDisplay};
use fluent_bundle::{FluentArgs, FluentValue};
use fluent_syntax::{ast, unicode::unescape_unicode_to_string};
use icu_decimal::DecimalFormatter;
use icu_decimal::input::Decimal;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_experimental::dimension::currency::{
    CurrencyCode,
    formatter::{CurrencyFormatter, CurrencyFormatterPreferences},
    long_formatter::LongCurrencyFormatter,
    options::Width,
};
use icu_experimental::dimension::percent::formatter::{
    PercentFormatter, PercentFormatterPreferences,
};
use icu_experimental::dimension::percent::options::Display;
use icu_experimental::dimension::units::{formatter::UnitsFormatter, options::Width as UnitWidth};
use icu_experimental::relativetime::options::Numeric;
use icu_experimental::relativetime::{RelativeTimeFormatter, RelativeTimeFormatterOptions};
use icu_locale::Locale;

use crate::decimal::{
    DecimalFormatError, MAX_FLUENT_FRACTION_DIGITS, bounded_integer, is_shared_number_operand,
    parse_exact_decimal, round_half_expand,
};
use crate::formatting::{FormattingFailure, mark_format_failure};
use crate::normalize_unicode_locale;

fn display_locale(locale: &str) -> Result<Locale, DecimalFormatError> {
    normalize_unicode_locale(locale)
        .and_then(|locale| locale.parse::<Locale>().ok())
        .ok_or(DecimalFormatError::InvalidLocale)
}

/// Reusable locale-aware percent formatter for exact decimal ratios.
///
/// Input is a ratio: `"0.1250"` means 12.50 percent, not 0.1250 percent.
/// No floating-point conversion or rounding is performed. The visible
/// fractional scale after shifting by two decimal places is preserved.
pub struct UiPercentFormatter {
    formatter: PercentFormatter<DecimalFormatter>,
    explicit_sign: PercentFormatter<DecimalFormatter>,
}

impl UiPercentFormatter {
    /// Construct a formatter with locale-default grouping and percent patterns.
    pub fn new(locale: &str) -> Result<Self, DecimalFormatError> {
        Self::new_with_grouping(locale, true)
    }

    /// Construct a formatter with an explicit grouping policy.
    pub fn new_with_grouping(locale: &str, use_grouping: bool) -> Result<Self, DecimalFormatError> {
        let locale = display_locale(locale)?;
        let prefs: PercentFormatterPreferences = (&locale).into();
        let mut options = DecimalFormatterOptions::default();
        options.grouping_strategy = Some(if use_grouping {
            GroupingStrategy::Auto
        } else {
            GroupingStrategy::Never
        });
        let decimal = || {
            DecimalFormatter::try_new((&prefs).into(), options)
                .map_err(|_| DecimalFormatError::FormatterUnavailable)
        };
        let formatter =
            PercentFormatter::try_new_with_decimal_formatter(prefs, decimal()?, Default::default())
                .map_err(|_| DecimalFormatError::FormatterUnavailable)?;
        let explicit_sign = PercentFormatter::try_new_with_decimal_formatter(
            prefs,
            decimal()?,
            Display::ExplicitSign.into(),
        )
        .map_err(|_| DecimalFormatError::FormatterUnavailable)?;
        Ok(Self {
            formatter,
            explicit_sign,
        })
    }

    /// Formats a bounded exact ratio with a locale-specific percent pattern.
    pub fn format(&self, ratio: &str) -> Result<String, DecimalFormatError> {
        let decimal = parse_exact_decimal(ratio)?;
        Ok(self.format_ratio(decimal, None, None, SignDisplay::Auto))
    }

    fn format_ratio(
        &self,
        mut decimal: Decimal,
        minimum_fraction: Option<i16>,
        maximum_fraction: Option<i16>,
        sign_display: SignDisplay,
    ) -> String {
        // The input boundary is at most 256 bytes, far below the fixed_decimal
        // i16 magnitude limit even after the two-place shift.
        let original_sign = decimal.sign;
        decimal.multiply_pow10(2);
        decimal.trim_start();
        // A maximum is a precision ceiling, not a request to discard
        // authored trailing zeroes that already fit within that ceiling.
        let inherited_scale = -(*decimal.magnitude_range().start()).min(0);
        let scale_floor = match maximum_fraction {
            Some(maximum) => {
                round_half_expand(&mut decimal, -maximum);
                decimal.trim_end();
                inherited_scale.min(maximum)
            }
            None => inherited_scale,
        }
        .max(minimum_fraction.unwrap_or(0));
        let actual_scale = -(*decimal.magnitude_range().start()).min(0);
        decimal.pad_end(-actual_scale.max(scale_floor));
        // Match NUMBER and Intl signDisplay:auto even when a negative ratio
        // rounds to zero after scaling; no change to the selected precision.
        decimal.sign = original_sign;
        decimal.apply_sign_display(sign_display);
        // ICU's percent formatter places an explicit plus via its localized
        // signed pattern. Strip the decimal's plus to avoid a duplicate sign.
        if decimal.sign == Sign::Positive {
            decimal.sign = Sign::None;
            self.explicit_sign.format(&decimal).to_string()
        } else {
            self.formatter.format(&decimal).to_string()
        }
    }
}

/// Currency presentation, independent of monetary precision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiCurrencyDisplay {
    /// Locale-default currency symbol.
    #[default]
    Symbol,
    /// Narrow symbol, which may be ambiguous across currencies.
    NarrowSymbol,
    /// Localized currency name, with grammatical number.
    Name,
}

enum CurrencyDisplayFormatter {
    Symbol(CurrencyFormatter),
    Name(CurrencyFormatterPreferences),
}

/// Reusable locale-aware currency display formatter.
///
/// The caller supplies a validated, already scaled major-unit amount and
/// its currency code. This formatter preserves the supplied decimal scale
/// and does not implement currency minor-unit rules, exchange rates,
/// accounting signs or cash rounding. ICU supplies the requested symbol or
/// localized name; missing name data returns a typed formatting failure.
pub struct UiCurrencyFormatter {
    formatter: CurrencyDisplayFormatter,
}

impl UiCurrencyFormatter {
    /// Construct a formatter using locale-default grouping and currency symbols.
    pub fn new(locale: &str) -> Result<Self, DecimalFormatError> {
        Self::new_with_display(locale, UiCurrencyDisplay::Symbol)
    }

    /// Construct a formatter for a selected currency display mode.
    pub fn new_with_display(
        locale: &str,
        display: UiCurrencyDisplay,
    ) -> Result<Self, DecimalFormatError> {
        let locale = display_locale(locale)?;
        let prefs: CurrencyFormatterPreferences = (&locale).into();
        let formatter = match display {
            UiCurrencyDisplay::Symbol | UiCurrencyDisplay::NarrowSymbol => {
                let width = if display == UiCurrencyDisplay::Symbol {
                    Width::Short
                } else {
                    Width::Narrow
                };
                CurrencyDisplayFormatter::Symbol(
                    CurrencyFormatter::try_new(prefs, width.into())
                        .map_err(|_| DecimalFormatError::FormatterUnavailable)?,
                )
            }
            UiCurrencyDisplay::Name => CurrencyDisplayFormatter::Name(prefs),
        };
        Ok(Self { formatter })
    }

    /// Format an exact major-unit amount and an explicit uppercase currency code.
    ///
    /// A three-letter code is a syntactic display identifier, not proof of an
    /// assigned ISO 4217 currency or a valid business transaction. The money
    /// domain owns that validation and the required fractional scale.
    pub fn format(&self, amount: &str, currency: &str) -> Result<String, DecimalFormatError> {
        let currency = parse_currency_code(currency)?;
        let decimal = parse_exact_decimal(amount)?;
        self.format_amount(decimal, &currency)
    }

    fn format_amount(
        &self,
        mut decimal: Decimal,
        currency: &CurrencyCode,
    ) -> Result<String, DecimalFormatError> {
        decimal.trim_start();
        match &self.formatter {
            CurrencyDisplayFormatter::Symbol(formatter) => Ok(formatter
                .format_fixed_decimal(&decimal, currency)
                .to_string()),
            CurrencyDisplayFormatter::Name(prefs) => {
                // ICU loads currency-specific name data. Do not retain an
                // unbounded cache keyed by caller-controlled currency codes.
                let formatter = LongCurrencyFormatter::try_new(*prefs, currency)
                    .map_err(|_| DecimalFormatError::FormatterUnavailable)?;
                Ok(formatter.format_fixed_decimal(&decimal).to_string())
            }
        }
    }
}

fn parse_currency_code(currency: &str) -> Result<CurrencyCode, DecimalFormatError> {
    if currency.len() != 3 || !currency.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(DecimalFormatError::InvalidCurrencyCode);
    }
    currency
        .parse()
        .map(CurrencyCode)
        .map_err(|_| DecimalFormatError::InvalidCurrencyCode)
}

// Shared simple ECMA-402 units with native ICU4X display data. Compound
// units and conversion are deliberately outside this formatting contract.
const SUPPORTED_UNITS: &[&str] = &[
    "byte",
    "celsius",
    "centimeter",
    "day",
    "fahrenheit",
    "gigabyte",
    "gram",
    "hour",
    "kilobyte",
    "kilogram",
    "kilometer",
    "liter",
    "megabyte",
    "meter",
    "milliliter",
    "millimeter",
    "millisecond",
    "minute",
    "second",
    "week",
];

fn unit_identifier(value: &str) -> Option<&'static str> {
    SUPPORTED_UNITS.iter().copied().find(|unit| *unit == value)
}

fn relative_unit(value: &str) -> Option<&'static str> {
    const UNITS: &[&str] = &[
        "second", "minute", "hour", "day", "week", "month", "quarter", "year",
    ];
    UNITS.iter().copied().find(|unit| *unit == value)
}

fn relative_width(value: &str) -> Option<&'static str> {
    match value {
        "long" => Some("long"),
        "short" => Some("short"),
        "narrow" => Some("narrow"),
        _ => None,
    }
}

fn relative_options(named: &FluentArgs<'_>) -> Option<DimensionOptions> {
    let mut unit = None;
    let mut width = "long";
    let mut numeric = Numeric::Always;
    for (key, value) in named.iter() {
        let FluentValue::String(value) = value else {
            return None;
        };
        match key {
            "unit" => unit = Some(relative_unit(value)?),
            "style" => width = relative_width(value)?,
            "numeric" => {
                numeric = match value.as_ref() {
                    "always" => Numeric::Always,
                    "auto" => Numeric::Auto,
                    _ => return None,
                };
            }
            _ => return None,
        }
    }
    Some(DimensionOptions::Relative {
        unit: unit?,
        width,
        numeric,
    })
}

fn format_relative(
    locale: &str,
    unit: &str,
    width: &str,
    numeric: Numeric,
    decimal: Decimal,
) -> Option<String> {
    let locale = display_locale(locale).ok()?;
    let prefs = (&locale).into();
    let mut options = RelativeTimeFormatterOptions::default();
    options.numeric = numeric;
    let formatter = match (width, unit) {
        ("long", "second") => RelativeTimeFormatter::try_new_long_second(prefs, options),
        ("long", "minute") => RelativeTimeFormatter::try_new_long_minute(prefs, options),
        ("long", "hour") => RelativeTimeFormatter::try_new_long_hour(prefs, options),
        ("long", "day") => RelativeTimeFormatter::try_new_long_day(prefs, options),
        ("long", "week") => RelativeTimeFormatter::try_new_long_week(prefs, options),
        ("long", "month") => RelativeTimeFormatter::try_new_long_month(prefs, options),
        ("long", "quarter") => RelativeTimeFormatter::try_new_long_quarter(prefs, options),
        ("long", "year") => RelativeTimeFormatter::try_new_long_year(prefs, options),
        ("short", "second") => RelativeTimeFormatter::try_new_short_second(prefs, options),
        ("short", "minute") => RelativeTimeFormatter::try_new_short_minute(prefs, options),
        ("short", "hour") => RelativeTimeFormatter::try_new_short_hour(prefs, options),
        ("short", "day") => RelativeTimeFormatter::try_new_short_day(prefs, options),
        ("short", "week") => RelativeTimeFormatter::try_new_short_week(prefs, options),
        ("short", "month") => RelativeTimeFormatter::try_new_short_month(prefs, options),
        ("short", "quarter") => RelativeTimeFormatter::try_new_short_quarter(prefs, options),
        ("short", "year") => RelativeTimeFormatter::try_new_short_year(prefs, options),
        ("narrow", "second") => RelativeTimeFormatter::try_new_narrow_second(prefs, options),
        ("narrow", "minute") => RelativeTimeFormatter::try_new_narrow_minute(prefs, options),
        ("narrow", "hour") => RelativeTimeFormatter::try_new_narrow_hour(prefs, options),
        ("narrow", "day") => RelativeTimeFormatter::try_new_narrow_day(prefs, options),
        ("narrow", "week") => RelativeTimeFormatter::try_new_narrow_week(prefs, options),
        ("narrow", "month") => RelativeTimeFormatter::try_new_narrow_month(prefs, options),
        ("narrow", "quarter") => RelativeTimeFormatter::try_new_narrow_quarter(prefs, options),
        ("narrow", "year") => RelativeTimeFormatter::try_new_narrow_year(prefs, options),
        _ => return None,
    }
    .ok()?;
    Some(formatter.format(decimal).to_string())
}

enum DimensionOptions {
    Relative {
        unit: &'static str,
        width: &'static str,
        numeric: Numeric,
    },
    Unit {
        unit: &'static str,
        width: UnitWidth,
        sign_display: SignDisplay,
    },
    Percent {
        minimum_fraction: Option<i16>,
        maximum_fraction: Option<i16>,
        grouping: bool,
        sign_display: SignDisplay,
    },
    Currency(CurrencyCode, UiCurrencyDisplay, SignDisplay),
}

pub(crate) fn dimension_style(named: &FluentArgs<'_>) -> bool {
    matches!(
        named.get("style"),
        Some(FluentValue::String(style)) if matches!(style.as_ref(), "percent" | "currency" | "unit")
    )
}

// The same option parser serves catalog admission and runtime callbacks.
// Money precision belongs to the domain: do not allow FTL to round currency.
fn parse_options(named: &FluentArgs<'_>, implicit_style: Option<&str>) -> Option<DimensionOptions> {
    if implicit_style == Some("relative") {
        return relative_options(named);
    }
    let style = match (implicit_style, named.get("style")) {
        (Some(style), None) => style,
        (None, Some(FluentValue::String(style))) => style.as_ref(),
        // A direct display function cannot override its own style.
        _ => return None,
    };
    let mut currency = None;
    let mut unit = None;
    let mut unit_width = UnitWidth::Short;
    let mut currency_display = UiCurrencyDisplay::Symbol;
    let mut grouping = true;
    let mut sign_display = SignDisplay::Auto;
    let mut minimum_fraction = None;
    let mut maximum_fraction = None;

    for (key, value) in named.iter() {
        match (style, key, value) {
            (_, "style", FluentValue::String(_)) => {}
            (_, "useGrouping", FluentValue::String(value)) if value.as_ref() == "true" => {}
            (_, "useGrouping", value) if bounded_integer(value, 1, 1).is_some() => {}
            ("percent", "useGrouping", FluentValue::String(value)) if value.as_ref() == "false" => {
                grouping = false;
            }
            ("percent", "useGrouping", value) if bounded_integer(value, 0, 0).is_some() => {
                grouping = false;
            }
            (_, "signDisplay", FluentValue::String(value)) => {
                sign_display = match value.as_ref() {
                    "auto" => SignDisplay::Auto,
                    "always" => SignDisplay::Always,
                    "never" => SignDisplay::Never,
                    "exceptZero" => SignDisplay::ExceptZero,
                    "negative" => SignDisplay::Negative,
                    _ => return None,
                };
            }
            ("unit", "unit", FluentValue::String(value)) => {
                unit = Some(unit_identifier(value)?);
            }
            ("unit", "unitDisplay", FluentValue::String(value)) => {
                unit_width = match value.as_ref() {
                    "long" => UnitWidth::Long,
                    "short" => UnitWidth::Short,
                    "narrow" => UnitWidth::Narrow,
                    _ => return None,
                };
            }
            ("currency", "currency", FluentValue::String(value)) => {
                currency = Some(parse_currency_code(value).ok()?);
            }
            ("currency", "currencyDisplay", FluentValue::String(value)) => {
                currency_display = match value.as_ref() {
                    "symbol" => UiCurrencyDisplay::Symbol,
                    "narrowSymbol" => UiCurrencyDisplay::NarrowSymbol,
                    "name" => UiCurrencyDisplay::Name,
                    _ => return None,
                };
            }
            ("percent", "minimumFractionDigits", value) => {
                minimum_fraction = Some(
                    i16::try_from(bounded_integer(value, 0, MAX_FLUENT_FRACTION_DIGITS)?).ok()?,
                );
            }
            ("percent", "maximumFractionDigits", value) => {
                maximum_fraction = Some(
                    i16::try_from(bounded_integer(value, 0, MAX_FLUENT_FRACTION_DIGITS)?).ok()?,
                );
            }
            _ => return None,
        }
    }

    match style {
        "unit" => Some(DimensionOptions::Unit {
            unit: unit?,
            width: unit_width,
            sign_display,
        }),
        "currency" => Some(DimensionOptions::Currency(
            currency?,
            currency_display,
            sign_display,
        )),
        "percent"
            if minimum_fraction
                .zip(maximum_fraction)
                .is_none_or(|(min, max)| min <= max) =>
        {
            Some(DimensionOptions::Percent {
                minimum_fraction,
                maximum_fraction,
                grouping,
                sign_display,
            })
        }
        _ => None,
    }
}

fn parse_input(value: &FluentValue<'_>, options: &DimensionOptions) -> Option<Decimal> {
    if matches!(options, DimensionOptions::Relative { .. }) {
        let FluentValue::Number(number) = value else {
            return None;
        };
        if !is_shared_number_operand(number) {
            return None;
        }
        // Intl relative-time formatting uses a numeric operand, not the
        // authored visible scale. Bound precision to its default 3 digits.
        let mut decimal = parse_exact_decimal(&number.value.to_string()).ok()?;
        decimal.trim_start();
        decimal.trim_end();
        if *decimal.magnitude_range().start() < -3 {
            return None;
        }
        return Some(decimal);
    }
    match value {
        FluentValue::String(value) => parse_exact_decimal(value).ok(),
        FluentValue::Number(number)
            if matches!(
                options,
                DimensionOptions::Percent { .. } | DimensionOptions::Unit { .. }
            ) && is_shared_number_operand(number) =>
        {
            let mut decimal = parse_exact_decimal(&number.value.to_string()).ok()?;
            // A Fluent numeric literal can carry a visible fractional scale.
            // Preserve it before scaling the ratio, rather than padding the
            // final percent as though it were the original ratio.
            if let Some(minimum) = number.options.minimum_fraction_digits {
                let existing = (*decimal.magnitude_range().start()).min(0);
                decimal.pad_end(existing.min(-i16::try_from(minimum).ok()?));
            }
            Some(decimal)
        }
        _ => None,
    }
}

pub(crate) fn valid_dimension_call(
    positional: &ast::InlineExpression<&str>,
    named: &FluentArgs<'_>,
    implicit_style: Option<&str>,
) -> bool {
    let Some(options) = parse_options(named, implicit_style) else {
        return false;
    };
    match positional {
        ast::InlineExpression::StringLiteral { value } => parse_input(
            &FluentValue::from(unescape_unicode_to_string(value)),
            &options,
        )
        .is_some(),
        ast::InlineExpression::NumberLiteral { value } => {
            parse_input(&FluentValue::try_number(value), &options).is_some()
        }
        // Variables and references can only be checked at resolution time.
        _ => true,
    }
}

/// Currency/percent display functions return text, never a plural operand.
/// Fluent permits a function as a selector; reject this unsupported case
/// explicitly instead of letting all plural variants miss silently.
pub(crate) fn is_display_number_selector(selector: &ast::InlineExpression<&str>) -> bool {
    let ast::InlineExpression::FunctionReference { id, arguments } = selector else {
        return false;
    };
    matches!(
        id.name,
        crate::bundle::CURRENCY_FUNCTION
            | crate::bundle::PERCENT_FUNCTION
            | crate::bundle::UNIT_FUNCTION
            | crate::bundle::RELATIVE_TIME_FUNCTION
            | crate::bundle::LIST_FUNCTION
    )
        || (id.name == crate::bundle::NUMBER_FUNCTION
            && arguments.named.iter().any(|argument| {
                argument.name.name == "style"
                    && matches!(&argument.value,
                        ast::InlineExpression::StringLiteral { value }
                            if matches!(unescape_unicode_to_string(value).as_ref(), "currency" | "percent" | "unit"))
            }))
}

/// Fixed lazy formatter slots per source catalog. Neither a
/// request-controlled currency nor an amount becomes a cache key.
pub(crate) struct DimensionCache {
    locale: String,
    percent: [OnceLock<Result<UiPercentFormatter, DecimalFormatError>>; 2],
    currency: [OnceLock<Result<UiCurrencyFormatter, DecimalFormatError>>; 3],
}

impl DimensionCache {
    pub(crate) fn new(locale: &str) -> Self {
        Self {
            locale: locale.to_string(),
            percent: std::array::from_fn(|_| OnceLock::new()),
            currency: std::array::from_fn(|_| OnceLock::new()),
        }
    }

    pub(crate) fn format<'a>(
        &self,
        positional: &[FluentValue<'a>],
        named: &FluentArgs<'_>,
        implicit_style: Option<&str>,
    ) -> FluentValue<'a> {
        let result = (|| {
            let [value] = positional else { return None };
            let options = parse_options(named, implicit_style)?;
            let decimal = parse_input(value, &options)?;
            match options {
                DimensionOptions::Relative {
                    unit,
                    width,
                    numeric,
                } => format_relative(&self.locale, unit, width, numeric, decimal),
                DimensionOptions::Unit {
                    unit,
                    width,
                    sign_display,
                } => {
                    let locale = display_locale(&self.locale).ok()?;
                    let formatter =
                        UnitsFormatter::try_new((&locale).into(), unit, width.into()).ok()?;
                    let mut decimal = decimal.with_sign_display(sign_display);
                    decimal.trim_start();
                    Some(formatter.format_fixed_decimal(&decimal).to_string())
                }
                DimensionOptions::Percent {
                    minimum_fraction,
                    maximum_fraction,
                    grouping,
                    sign_display,
                } => {
                    let formatter = self.percent[usize::from(grouping)]
                        .get_or_init(|| {
                            UiPercentFormatter::new_with_grouping(&self.locale, grouping)
                        })
                        .as_ref()
                        .ok()?;
                    Some(formatter.format_ratio(
                        decimal,
                        minimum_fraction,
                        maximum_fraction,
                        sign_display,
                    ))
                }
                DimensionOptions::Currency(currency, display, sign_display) => {
                    let index = match display {
                        UiCurrencyDisplay::Symbol => 0,
                        UiCurrencyDisplay::NarrowSymbol => 1,
                        UiCurrencyDisplay::Name => 2,
                    };
                    let formatter = self.currency[index]
                        .get_or_init(|| {
                            UiCurrencyFormatter::new_with_display(&self.locale, display)
                        })
                        .as_ref()
                        .ok()?;
                    let decimal = decimal.with_sign_display(sign_display);
                    formatter.format_amount(decimal, &currency).ok()
                }
            }
        })();
        match result {
            Some(display) => display.into(),
            None => {
                mark_format_failure(FormattingFailure::Number);
                FluentValue::Error
            }
        }
    }
}
