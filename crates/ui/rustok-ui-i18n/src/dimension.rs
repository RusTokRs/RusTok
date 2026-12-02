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

use icu_decimal::DecimalFormatter;
use icu_experimental::dimension::currency::{CurrencyCode, formatter::CurrencyFormatter};
use icu_experimental::dimension::percent::formatter::PercentFormatter;
use icu_locale::Locale;

use crate::decimal::{DecimalFormatError, parse_exact_decimal};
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
}

impl UiPercentFormatter {
    /// Construct a formatter with locale-default grouping and percent patterns.
    pub fn new(locale: &str) -> Result<Self, DecimalFormatError> {
        let locale = display_locale(locale)?;
        let formatter = PercentFormatter::try_new((&locale).into(), Default::default())
            .map_err(|_| DecimalFormatError::FormatterUnavailable)?;
        Ok(Self { formatter })
    }

    /// Formats a bounded exact ratio with a locale-specific percent pattern.
    pub fn format(&self, ratio: &str) -> Result<String, DecimalFormatError> {
        let mut decimal = parse_exact_decimal(ratio)?;
        // The input boundary is at most 256 bytes, far below the fixed_decimal
        // i16 magnitude limit even after the two-place shift. No overflow or
        // precision loss is possible from this multiplication.
        decimal.multiply_pow10(2);
        decimal.trim_start();
        Ok(self.formatter.format(&decimal).to_string())
    }
}

/// Reusable locale-aware currency display formatter.
///
/// The caller supplies a validated, already scaled major-unit amount and
/// its currency code. This formatter preserves the supplied decimal scale
/// and does not implement currency minor-unit rules, exchange rates,
/// accounting signs or cash rounding. ICU's standard symbol is used; when
/// no symbol is available, ICU may display the code itself.
pub struct UiCurrencyFormatter {
    formatter: CurrencyFormatter,
}

impl UiCurrencyFormatter {
    /// Construct a formatter using locale-default grouping and currency symbols.
    pub fn new(locale: &str) -> Result<Self, DecimalFormatError> {
        let locale = display_locale(locale)?;
        let formatter = CurrencyFormatter::try_new((&locale).into(), Default::default())
            .map_err(|_| DecimalFormatError::FormatterUnavailable)?;
        Ok(Self { formatter })
    }

    /// Format an exact major-unit amount and an explicit uppercase currency code.
    ///
    /// A three-letter code is a syntactic display identifier, not proof of an
    /// assigned ISO 4217 currency or a valid business transaction. The money
    /// domain owns that validation and the required fractional scale.
    pub fn format(&self, amount: &str, currency: &str) -> Result<String, DecimalFormatError> {
        if currency.len() != 3 || !currency.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return Err(DecimalFormatError::InvalidCurrencyCode);
        }
        let currency = CurrencyCode(
            currency.parse().map_err(|_| DecimalFormatError::InvalidCurrencyCode)?,
        );
        let mut decimal = parse_exact_decimal(amount)?;
        decimal.trim_start();
        Ok(self.formatter.format_fixed_decimal(&decimal, &currency).to_string())
    }
}
