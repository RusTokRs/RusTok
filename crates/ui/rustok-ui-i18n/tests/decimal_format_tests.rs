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
fn exact_decimal_preserves_scale_and_does_not_round_through_f64() {
    let formatter = UiDecimalFormatter::new("en-US", true).expect("formatter");
    assert_eq!(
        formatter.format("9007199254740993.2500").expect("format"),
        "9,007,199,254,740,993.2500"
    );
    assert_eq!(formatter.format("-1234.50").expect("format"), "-1,234.50");

    let ungrouped = UiDecimalFormatter::new("en-US", false).expect("formatter");
    assert_eq!(ungrouped.format("1234.50").expect("format"), "1234.50");
}

#[test]
fn grouping_decimal_separator_and_numbering_system_follow_cldr() {
    let german = UiDecimalFormatter::new("de-DE", true).expect("formatter");
    assert_eq!(german.format("1234.50").expect("format"), "1.234,50");

    let bangla = UiDecimalFormatter::new("bn", true).expect("formatter");
    assert_eq!(bangla.format("1000007").expect("format"), "১০,০০,০০৭");

    let thai = UiDecimalFormatter::new("th-u-nu-thai", true).expect("formatter");
    assert_eq!(thai.format("1000007").expect("format"), "๑,๐๐๐,๐๐๗");
}

#[test]
fn invalid_and_amplifying_decimal_inputs_are_rejected_without_echoing_values() {
    let formatter = UiDecimalFormatter::new("en", true).expect("formatter");
    for value in ["", "-", ".5", "1.", " 12", "12 ", "1e32767", "NaN", "Inf", "1,000", "١٢", "+1", "1.2.3"] {
        assert_eq!(formatter.format(value), Err(DecimalFormatError::InvalidDecimal));
    }
    let oversized = "9".repeat(MAX_DECIMAL_INPUT_LEN + 1);
    let error = formatter.format(&oversized).expect_err("input is bounded");
    assert_eq!(
        error,
        DecimalFormatError::InputTooLong {
            length: MAX_DECIMAL_INPUT_LEN + 1,
            max_len: MAX_DECIMAL_INPUT_LEN,
        }
    );
    assert!(!error.to_string().contains(&oversized));
    assert!(matches!(
        UiDecimalFormatter::new("invalid!locale", true),
        Err(DecimalFormatError::InvalidLocale)
    ));
    assert!(matches!(
        UiDecimalFormatter::new(&" ".repeat(MAX_LOCALE_TAG_LEN + 1), true),
        Err(DecimalFormatError::InvalidLocale)
    ));
}

#[test]
fn localized_display_value_can_be_interpolated_without_changing_plural_selection() {
    const SOURCE: &str = r#"
items = { $count ->
    [one] { $display } item
   *[other] { $display } items
}
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let formatter = UiDecimalFormatter::new("en", true).expect("formatter");
    let display = formatter.format("1234").expect("format");
    let args = fluent_args!(count = 1234, display = display.as_str());
    let rendered = messages.try_format(Some("en"), "items", Some(&args)).expect("message");
    assert_eq!(rendered.replace(['\u{2068}', '\u{2069}'], ""), "1,234 items");
}
