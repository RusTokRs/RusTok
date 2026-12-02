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

#[test]
fn fluent_localizes_numbers_in_every_catalog_mode_using_source_locale() {
    const SOURCE: &str = r#"
amount = { NUMBER($amount, minimumFractionDigits: 2) }
plain = { $amount }
ungrouped = { NUMBER($amount, useGrouping: "false", minimumIntegerDigits: 6) }
items = { $count ->
    [one] one
   *[other] { $count } items
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE), ("bn", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog");
    let args = fluent_args!(amount = 1234.5);
    for (locale, expected) in [("en", "1,234.50"), ("de-DE", "1.234,50"), ("bn", "১,২৩৪.৫০")] {
        for result in [
            eager.try_format(Some(locale), "amount", Some(&args)),
            lazy.try_format(Some(locale), "amount", Some(&args)),
            prepared.try_format(Some(locale), "amount", Some(&args)),
        ] {
            assert_eq!(result.expect("localized amount").replace(['\u{2068}', '\u{2069}'], ""), expected);
        }
    }
    assert_eq!(eager.t(Some("de"), "missing", "fallback"), "fallback");
    assert_eq!(eager.try_format(Some("de"), "plain", Some(&args)).unwrap(), "1.234,5");
    assert_eq!(eager.try_format(Some("de"), "ungrouped", Some(&args)).unwrap(), "001234,5");
    let args = fluent_args!(count = 1);
    assert_eq!(eager.try_format(Some("en"), "items", Some(&args)).unwrap(), "one");
    let args = fluent_args!(count = 1234);
    assert_eq!(eager.try_format(Some("en"), "items", Some(&args)).unwrap().replace(['\u{2068}', '\u{2069}'], ""), "1,234 items");
}

#[test]
fn unsafe_numeric_arguments_fail_before_fluent_plural_resolution() {
    const SOURCE: &str = "items = { $count ->\n    [one] one\n   *[other] { $count }\n}\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog");
    for count in [f64::NAN, f64::INFINITY, 1e30, 1e-30] {
        let args = fluent_args!(count = count);
        for result in [
            eager.try_format(Some("en"), "items", Some(&args)),
            lazy.try_format(Some("en"), "items", Some(&args)),
            prepared.try_format(Some("en"), "items", Some(&args)),
        ] {
            assert!(matches!(result, Err(I18nError::InvalidNumericArgument { .. })));
        }
        assert_eq!(eager.format(Some("en"), "items", Some(&args), "fallback"), "fallback");
    }
}

#[test]
fn unsupported_or_unsafe_number_options_fail_at_ingestion() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { NUMBER($n, minimumFractionDigits: 999999999) }\n",
        "value = { NUMBER($n, style: \"currency\") }\n",
        "value = { NUMBER($n, maximumFractionDigits: 2) }\n",
        "value = { NUMBER($n, minimumIntegerDigits: 0) }\n",
        "value = { 0.0000000000000000000000001 }\n",
        "value = ok\n    .label = { NUMBER($n, useGrouping: \"invalid\") }\n",
        "-term = { NUMBER($n, minimumFractionDigits: 20) }\nvalue = { -term }\n",
    ] {
        assert!(matches!(build_fluent_bundle("en", source), Err(BundleBuildError::InvalidNumber { .. })), "{source}");
        assert!(matches!(extract_locale_entry_schemas("en", source), Err(BundleBuildError::InvalidNumber { .. })), "{source}");
    }
}
