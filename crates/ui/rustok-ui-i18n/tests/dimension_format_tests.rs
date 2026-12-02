/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::prelude::*;

#[test]
fn percent_ratios_scale_exactly_and_use_locale_patterns() {
    let en = UiPercentFormatter::new("en-US").unwrap();
    assert_eq!(en.format("0.1250").unwrap(), "12.50%");
    assert_eq!(en.format("-0.125").unwrap(), "-12.5%");
    assert_eq!(en.format("0").unwrap(), "0%");
    assert_eq!(en.format("1.00").unwrap(), "100%");
    assert_eq!(en.format("90071992547409.9300").unwrap(), "9,007,199,254,740,993.00%");

    let tr = UiPercentFormatter::new("tr").unwrap();
    assert_eq!(tr.format("0.1250").unwrap(), "%12,50");
    let fr = UiPercentFormatter::new("fr-FR").unwrap();
    assert_eq!(fr.format("0.1250").unwrap(), "12,50\u{a0}%");
}

#[test]
fn currency_display_preserves_exact_major_units_and_domain_scale() {
    let en = UiCurrencyFormatter::new("en-US").unwrap();
    assert_eq!(en.format("9007199254740993.2500", "USD").unwrap(), "$9,007,199,254,740,993.2500");
    assert_eq!(en.format("-12.50", "USD").unwrap(), "-$12.50");
    assert_eq!(en.format("12", "USD").unwrap(), "$12");
    assert!(en.format("12.345", "KWD").unwrap().contains("12.345"));

    let de = UiCurrencyFormatter::new("de-DE").unwrap();
    assert_eq!(de.format("1234.50", "EUR").unwrap(), "1.234,50\u{a0}€");
    let unknown = en.format("1.20", "ZZZ").unwrap();
    assert!(unknown.contains("ZZZ"));
    assert!(unknown.contains("1.20"));
}

#[test]
fn percent_and_currency_share_a_bounded_exact_input_contract() {
    let percent = UiPercentFormatter::new("en").unwrap();
    let money = UiCurrencyFormatter::new("en").unwrap();
    for input in ["", "1e99", "NaN", " 1", "1,000", "1.", "+1", "١٢"] {
        assert_eq!(percent.format(input), Err(DecimalFormatError::InvalidDecimal));
        assert_eq!(money.format(input, "USD"), Err(DecimalFormatError::InvalidDecimal));
    }

    let oversized = "9".repeat(MAX_DECIMAL_INPUT_LEN + 1);
    let error = DecimalFormatError::InputTooLong {
        length: MAX_DECIMAL_INPUT_LEN + 1,
        max_len: MAX_DECIMAL_INPUT_LEN,
    };
    assert_eq!(percent.format(&oversized), Err(error));
    assert_eq!(money.format(&oversized, "USD"), Err(error));

    for code in ["", "usd", " USD", "US1", "US", "EURO", "€€€"] {
        assert_eq!(money.format("1.20", code), Err(DecimalFormatError::InvalidCurrencyCode));
    }
    assert!(matches!(UiCurrencyFormatter::new("invalid!locale"), Err(DecimalFormatError::InvalidLocale)));
    assert!(matches!(UiPercentFormatter::new("invalid!locale"), Err(DecimalFormatError::InvalidLocale)));
}

#[test]
fn exact_money_and_percent_can_be_interpolated_without_numeric_coercion() {
    const SOURCE: &str = "offer = Price: { $price }; discount: { $discount }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let messages = UiMessages::new("en", BUNDLES);
    let price = UiCurrencyFormatter::new("en-US").unwrap()
        .format("9007199254740993.25", "USD").unwrap();
    let discount = UiPercentFormatter::new("en-US").unwrap().format("0.125").unwrap();
    let args = fluent_args!(price = price.as_str(), discount = discount.as_str());
    let rendered = messages.try_format(Some("en"), "offer", Some(&args)).unwrap();
    assert_eq!(rendered.replace(['\u{2068}', '\u{2069}'], ""), "Price: $9,007,199,254,740,993.25; discount: 12.5%");
    assert!(rendered.contains('\u{2068}'));
    assert!(rendered.contains('\u{2069}'));
}
