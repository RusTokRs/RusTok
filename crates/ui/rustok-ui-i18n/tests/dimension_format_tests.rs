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
    assert_eq!(
        en.format("90071992547409.9300").unwrap(),
        "9,007,199,254,740,993.00%"
    );

    let tr = UiPercentFormatter::new("tr").unwrap();
    assert_eq!(tr.format("0.1250").unwrap(), "%12,50");
    let fr = UiPercentFormatter::new("fr-FR").unwrap();
    assert_eq!(fr.format("0.1250").unwrap(), "12,50\u{a0}%");
}

#[test]
fn currency_display_preserves_exact_major_units_and_domain_scale() {
    let en = UiCurrencyFormatter::new("en-US").unwrap();
    assert_eq!(
        en.format("9007199254740993.2500", "USD").unwrap(),
        "$9,007,199,254,740,993.2500"
    );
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
        assert_eq!(
            percent.format(input),
            Err(DecimalFormatError::InvalidDecimal)
        );
        assert_eq!(
            money.format(input, "USD"),
            Err(DecimalFormatError::InvalidDecimal)
        );
    }

    let oversized = "9".repeat(MAX_DECIMAL_INPUT_LEN + 1);
    let error = DecimalFormatError::InputTooLong {
        length: MAX_DECIMAL_INPUT_LEN + 1,
        max_len: MAX_DECIMAL_INPUT_LEN,
    };
    assert_eq!(percent.format(&oversized), Err(error));
    assert_eq!(money.format(&oversized, "USD"), Err(error));

    for code in ["", "usd", " USD", "US1", "US", "EURO", "€€€"] {
        assert_eq!(
            money.format("1.20", code),
            Err(DecimalFormatError::InvalidCurrencyCode)
        );
    }
    assert!(matches!(
        UiCurrencyFormatter::new("invalid!locale"),
        Err(DecimalFormatError::InvalidLocale)
    ));
    assert!(matches!(
        UiPercentFormatter::new("invalid!locale"),
        Err(DecimalFormatError::InvalidLocale)
    ));
}

#[test]
fn exact_money_and_percent_can_be_interpolated_without_numeric_coercion() {
    const SOURCE: &str = "offer = Price: { $price }; discount: { $discount }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let messages = UiMessages::new("en", BUNDLES);
    let price = UiCurrencyFormatter::new("en-US")
        .unwrap()
        .format("9007199254740993.25", "USD")
        .unwrap();
    let discount = UiPercentFormatter::new("en-US")
        .unwrap()
        .format("0.125")
        .unwrap();
    let args = fluent_args!(price = price.as_str(), discount = discount.as_str());
    let rendered = messages
        .try_format(Some("en"), "offer", Some(&args))
        .unwrap();
    assert_eq!(
        rendered.replace(['\u{2068}', '\u{2069}'], ""),
        "Price: $9,007,199,254,740,993.25; discount: 12.5%"
    );
    assert!(rendered.contains('\u{2068}'));
    assert!(rendered.contains('\u{2069}'));
}

#[test]
fn fluent_dimension_styles_use_the_source_catalog_and_preserve_exact_money() {
    const SOURCE: &str = r#"
price = { NUMBER($amount, style: "currency", currency: "EUR") }
discount = { NUMBER($ratio, style: "percent") }
fixed = { NUMBER($ratio, style: "percent", minimumFractionDigits: 2, maximumFractionDigits: 2) }
literal = { NUMBER("9007199254740993.2500", style: "currency", currency: "EUR") }
offer = Price: { NUMBER($amount, style: "currency", currency: "EUR") }
field = Offer
    .label = { NUMBER($ratio, style: "percent") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("dimension catalog");
    let args = fluent_args!(amount = "9007199254740993.2500", ratio = "0.1250");
    for locale in ["en", "de-DE"] {
        let catalog_locale = if locale == "en" { "en" } else { "de" };
        let money = UiCurrencyFormatter::new(catalog_locale)
            .unwrap()
            .format("9007199254740993.2500", "EUR")
            .unwrap();
        let percent = UiPercentFormatter::new(catalog_locale)
            .unwrap()
            .format("0.1250")
            .unwrap();
        for (key, expected) in [
            ("price", &money),
            ("literal", &money),
            ("discount", &percent),
            ("fixed", &percent),
        ] {
            for result in [
                eager.try_format(Some(locale), key, Some(&args)),
                lazy.try_format(Some(locale), key, Some(&args)),
                prepared.try_format(Some(locale), key, Some(&args)),
            ] {
                assert_eq!(
                    result.unwrap().replace(['\u{2068}', '\u{2069}'], ""),
                    *expected
                );
            }
        }
        let rendered = eager
            .try_format(Some(locale), "offer", Some(&args))
            .unwrap();
        assert!(rendered.contains('\u{2068}') && rendered.contains('\u{2069}'));
        assert_eq!(
            prepared
                .try_format_attribute(Some(locale), "field", "label", Some(&args))
                .unwrap()
                .replace(['\u{2068}', '\u{2069}'], ""),
            percent
        );
    }
}

#[test]
fn percent_rounds_after_scaling_and_preserves_literal_scale() {
    const SOURCE: &str = r#"
plain = { NUMBER($ratio, style: "percent") }
fixed = { NUMBER($ratio, style: "percent", minimumFractionDigits: 2, maximumFractionDigits: 2) }
whole = { NUMBER($ratio, style: "percent", maximumFractionDigits: 0) }
padded = { NUMBER($ratio, style: "percent", minimumFractionDigits: 3) }
literal = { NUMBER(0.1250, style: "percent") }
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    for (key, ratio, expected) in [
        ("plain", 0.125, "12.5%"),
        ("fixed", 0.10005, "10.01%"),
        ("fixed", -0.10005, "-10.01%"),
        ("whole", 0.125, "13%"),
        ("padded", 0.125, "12.500%"),
        ("padded", 0.125678, "12.5678%"),
    ] {
        let args = fluent_args!(ratio = ratio);
        assert_eq!(
            messages.try_format(Some("en"), key, Some(&args)).unwrap(),
            expected
        );
    }
    assert_eq!(
        messages.try_format(Some("en"), "literal", None).unwrap(),
        "12.50%"
    );
}

#[test]
fn dimension_number_rejects_lossy_money_options_and_direct_selectors() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { NUMBER(123.45, style: \"currency\", currency: \"USD\") }\n",
        "value = { NUMBER($n, style: \"currency\", currency: \"usd\") }\n",
        "value = { NUMBER($n, style: \"currency\", currency: \"USD\", maximumFractionDigits: 2) }\n",
        "value = { NUMBER($n, style: \"currency\", currency: \"USD\", currencyDisplay: \"invalid\") }\n",
        "value = { NUMBER($n, style: \"percent\", currency: \"USD\") }\n",
        "value = { NUMBER($n, style: \"percent\", useGrouping: \"invalid\") }\n",
        "value = { NUMBER($n, style: \"percent\", minimumFractionDigits: 3, maximumFractionDigits: 2) }\n",
        "value = { NUMBER(\"NaN\", style: \"percent\") }\n",
        "value = { NUMBER($n, style: \"percent\") ->\n    [one] one\n   *[other] other\n}\n",
        "value = { NUMBER($n, style: \"currency\", currency: \"USD\") ->\n    [one] one\n   *[other] other\n}\n",
    ] {
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::InvalidNumber { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::InvalidNumber { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn dimension_runtime_failures_use_fallback_and_do_not_change_separate_plural_count() {
    const SOURCE: &str = r#"
money = { NUMBER($amount, style: "currency", currency: "USD") }
percent = { NUMBER($amount, style: "percent") }
items = { $count ->
    [one] One item at { NUMBER($amount, style: "currency", currency: "USD") }
   *[other] Items at { NUMBER($amount, style: "currency", currency: "USD") }
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let numeric = fluent_args!(amount = 12.50);
    let invalid = fluent_args!(amount = "not a number");
    for (key, args) in [
        ("money", &numeric),
        ("money", &invalid),
        ("percent", &invalid),
    ] {
        for result in [
            eager.try_format(Some("en"), key, Some(args)),
            lazy.try_format(Some("en"), key, Some(args)),
            prepared.try_format(Some("en"), key, Some(args)),
        ] {
            assert!(matches!(
                result,
                Err(I18nError::NumericFormattingFailed { .. })
            ));
        }
        assert_eq!(
            eager.format(Some("en"), key, Some(args), "fallback"),
            "fallback"
        );
    }
    let valid = fluent_args!(count = 1, amount = "12.50");
    assert_eq!(
        eager
            .try_format(Some("en"), "items", Some(&valid))
            .unwrap()
            .replace(['\u{2068}', '\u{2069}'], ""),
        "One item at $12.50",
    );
}

#[test]
fn escaped_dimension_literals_are_decoded_before_validation_and_selector_checks() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    const SOURCE: &str = r#"
value = { NUMBER("0.\u003125", style: "\u0070ercent") }
money = { NUMBER("1.\u0032", style: "currency", currency: "\u0055SD") }
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages.prepare().unwrap();
    assert_eq!(
        prepared.try_format(Some("en"), "value", None).unwrap(),
        "12.5%"
    );
    assert_eq!(
        prepared.try_format(Some("en"), "money", None).unwrap(),
        UiCurrencyFormatter::new("en")
            .unwrap()
            .format("1.2", "USD")
            .unwrap()
    );

    const BAD: &str = r#"
value = { NUMBER($ratio, style: "\u0070ercent") ->
    [one] one
   *[other] other
}
"#;
    assert!(matches!(
        build_fluent_bundle("en", BAD),
        Err(BundleBuildError::InvalidNumber { .. })
    ));
    assert!(matches!(
        extract_locale_entry_schemas("en", BAD),
        Err(BundleBuildError::InvalidNumber { .. })
    ));
}

#[test]
fn percent_maximum_precision_preserves_or_clamps_the_scaled_input_scale() {
    const SOURCE: &str = r#"
wide = { NUMBER($ratio, style: "percent", maximumFractionDigits: 3) }
narrow = { NUMBER($ratio, style: "percent", maximumFractionDigits: 1) }
fixed = { NUMBER($ratio, style: "percent", minimumFractionDigits: 2, maximumFractionDigits: 3) }
whole = { NUMBER($ratio, style: "percent", maximumFractionDigits: -0) }
literal = { NUMBER(0.1250, style: "percent", maximumFractionDigits: 3) }
nested = { NUMBER(NUMBER($ratio, minimumFractionDigits: 4), style: "percent", maximumFractionDigits: 3) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("valid percent options");

    for (key, ratio, expected) in [
        ("wide", "0.1250", "12.50%"),
        ("wide", "0.125", "12.5%"),
        ("wide", "0.12000", "12.000%"),
        ("wide", "0.12", "12%"),
        ("narrow", "0.1250", "12.5%"),
        ("narrow", "0.1295", "13.0%"),
        ("narrow", "-0.1295", "-13.0%"),
        ("fixed", "0.12", "12.00%"),
        ("fixed", "0.12500", "12.500%"),
        ("whole", "0.1250", "13%"),
        ("wide", "0.00000", "0.000%"),
    ] {
        let args = fluent_args!(ratio = ratio);
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{key}: {ratio}");
        }
    }

    let numeric = fluent_args!(ratio = 0.125);
    for result in [
        eager.try_format(Some("en"), "literal", None),
        lazy.try_format(Some("en"), "literal", None),
        prepared.try_format(Some("en"), "literal", None),
        eager.try_format(Some("en"), "nested", Some(&numeric)),
        lazy.try_format(Some("en"), "nested", Some(&numeric)),
        prepared.try_format(Some("en"), "nested", Some(&numeric)),
    ] {
        assert_eq!(result.unwrap(), "12.50%");
    }
}

#[test]
fn dimension_grouping_accepts_numeric_true_and_preserves_domain_scale() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    const SOURCE: &str = r#"
money = { NUMBER($amount, style: "currency", currency: "USD", useGrouping: 1) }
money-text = { NUMBER($amount, style: "currency", currency: "USD", useGrouping: "true") }
ratio = { NUMBER($ratio, style: "percent", useGrouping: 1) }
ratio-text = { NUMBER($ratio, style: "percent", useGrouping: "true") }
rounded = { NUMBER($ratio, style: "percent", maximumFractionDigits: 2, useGrouping: 1) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(amount = "9007199254740993.2500", ratio = "12345.1250");
    for locale in ["en", "de"] {
        let money = UiCurrencyFormatter::new(locale)
            .unwrap()
            .format("9007199254740993.2500", "USD")
            .unwrap();
        let ratio = UiPercentFormatter::new(locale)
            .unwrap()
            .format("12345.1250")
            .unwrap();
        for (key, expected) in [
            ("money", &money),
            ("money-text", &money),
            ("ratio", &ratio),
            ("ratio-text", &ratio),
            ("rounded", &ratio),
        ] {
            for result in [
                eager.try_format(Some(locale), key, Some(&args)),
                lazy.try_format(Some(locale), key, Some(&args)),
                prepared.try_format(Some(locale), key, Some(&args)),
            ] {
                assert_eq!(&result.unwrap(), expected, "{locale} {key}");
            }
        }
    }

    for style in ["\"percent\"", "\"currency\", currency: \"USD\""] {
        for flag in ["0", "-0", "2", "0.5", "\"false\"", "\"1\""] {
            if style == "\"percent\"" && matches!(flag, "0" | "-0" | "\"false\"") {
                continue;
            }
            let source = format!("value = {{ NUMBER($n, style: {style}, useGrouping: {flag}) }}\n");
            assert!(
                matches!(
                    build_fluent_bundle("en", &source),
                    Err(BundleBuildError::InvalidNumber { .. })
                ),
                "{source}"
            );
            assert!(
                matches!(
                    extract_locale_entry_schemas("en", &source),
                    Err(BundleBuildError::InvalidNumber { .. })
                ),
                "{source}"
            );
        }
    }
}

#[test]
fn dimension_parity_exact_currency_and_percent_half_expand_vectors() {
    const SOURCE: &str = r#"
money = { NUMBER($amount, style: "currency", currency: "USD") }
ratio = { NUMBER($ratio, style: "percent", minimumFractionDigits: 2, maximumFractionDigits: 2) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();

    // Shared vectors with next-fluent's explicit CURRENCY/PERCENT options.
    // The common subset supplies money scale from the domain, not ISO defaults.
    for (key, arg, value, expected) in [
        (
            "money",
            "amount",
            "9007199254740993.2500",
            "$9,007,199,254,740,993.2500",
        ),
        ("money", "amount", "-12.3400", "-$12.3400"),
        ("money", "amount", "00012.3400", "$12.3400"),
        ("ratio", "ratio", "0.12505", "12.51%"),
        ("ratio", "ratio", "-0.12505", "-12.51%"),
        ("ratio", "ratio", "0.00005", "0.01%"),
        ("ratio", "ratio", "-0.00005", "-0.01%"),
        ("ratio", "ratio", "0.99995", "100.00%"),
        ("ratio", "ratio", "0.12", "12.00%"),
    ] {
        let mut args = FluentArgs::new();
        args.set(arg, value);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{key}: {value}");
        }
    }
}

#[test]
fn direct_display_functions_share_number_dimension_contract() {
    const SOURCE: &str = r#"
money = { CURRENCY($amount, currency: "USD") }
money-style = { NUMBER($amount, style: "currency", currency: "USD") }
ratio = { PERCENT($ratio, minimumFractionDigits: 2, maximumFractionDigits: 2) }
ratio-style = { NUMBER($ratio, style: "percent", minimumFractionDigits: 2, maximumFractionDigits: 2) }
nested = { PERCENT(NUMBER($n, minimumFractionDigits: 4)) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE), ("de-DE", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(
        amount = "9007199254740993.25",
        ratio = "-0.12505",
        n = 0.125
    );
    for locale in ["en-US", "de-DE"] {
        for (direct, style) in [("money", "money-style"), ("ratio", "ratio-style")] {
            let expected = eager.try_format(Some(locale), style, Some(&args)).unwrap();
            for result in [
                eager.try_format(Some(locale), direct, Some(&args)),
                lazy.try_format(Some(locale), direct, Some(&args)),
                prepared.try_format(Some(locale), direct, Some(&args)),
            ] {
                assert_eq!(result.unwrap(), expected, "{locale}: {direct}");
            }
        }
    }
    assert_eq!(
        prepared
            .try_format(Some("en-US"), "money", Some(&args))
            .unwrap(),
        "$9,007,199,254,740,993.25"
    );
    assert_eq!(
        prepared
            .try_format(Some("en-US"), "ratio", Some(&args))
            .unwrap(),
        "-12.51%"
    );
    assert_eq!(
        prepared
            .try_format(Some("en-US"), "nested", Some(&args))
            .unwrap(),
        "12.50%"
    );
    for (key, invalid) in [
        ("money", fluent_args!(amount = 12.5)),
        ("money", fluent_args!(amount = "NaN")),
        ("ratio", fluent_args!(ratio = "1e2")),
    ] {
        for result in [
            eager.try_format(Some("en-US"), key, Some(&invalid)),
            lazy.try_format(Some("en-US"), key, Some(&invalid)),
            prepared.try_format(Some("en-US"), key, Some(&invalid)),
        ] {
            assert!(matches!(
                result,
                Err(I18nError::NumericFormattingFailed { .. })
            ));
        }
        assert_eq!(
            eager.format(Some("en-US"), key, Some(&invalid), "fallback"),
            "fallback"
        );
    }
}

#[test]
fn direct_display_functions_reject_invalid_catalog_options_and_selectors() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        r#"value = { CURRENCY($n) }"#,
        r#"value = { CURRENCY(12.5, currency: "USD") }"#,
        r#"value = { CURRENCY($n, currency: "usd") }"#,
        r#"value = { CURRENCY($n, currency: "USD", maximumFractionDigits: 2) }"#,
        r#"value = { CURRENCY($n, currency: "USD", style: "currency") }"#,
        r#"value = { PERCENT($n, style: "currency") }"#,
        r#"value = { PERCENT($n, minimumFractionDigits: 3, maximumFractionDigits: 2) }"#,
        r#"value = { PERCENT($n, maximumFractionDigits: 20) }"#,
        r#"value = { PERCENT($n, 1) }"#,
        r#"value = { PERCENT("1e2") }"#,
        "value = { PERCENT($n) ->\n    [one] one\n   *[other] other\n}",
        "value = { CURRENCY($n, currency: \"USD\") ->\n    [one] one\n   *[other] other\n}",
    ] {
        let source = format!("{source}\n");
        assert!(
            matches!(
                build_fluent_bundle("en", &source),
                Err(BundleBuildError::InvalidNumber { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", &source),
                Err(BundleBuildError::InvalidNumber { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn percent_default_scale_and_signed_zero_are_preserved() {
    const SOURCE: &str = r#"
plain = { PERCENT($ratio) }
floor = { PERCENT($ratio, minimumFractionDigits: 2) }
fixed = { PERCENT($ratio, minimumFractionDigits: 2, maximumFractionDigits: 2) }
whole = { PERCENT($ratio, maximumFractionDigits: 0) }
money = { CURRENCY($amount, currency: "USD") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, ratio, expected) in [
        ("plain", "0.1250", "12.50%"),
        ("plain", "0.125678", "12.5678%"),
        ("floor", "0.125678", "12.5678%"),
        ("plain", "-0.0000", "-0.00%"),
        ("fixed", "-0.00004", "-0.00%"),
        ("fixed", "0.00004", "0.00%"),
        ("fixed", "-0.00005", "-0.01%"),
        ("whole", "-0.004", "-0%"),
        ("whole", "-0.005", "-1%"),
    ] {
        let args = fluent_args!(ratio = ratio);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{key}: {ratio}");
        }
    }
    for (amount, expected) in [
        ("12", "$12"),
        ("12.3456", "$12.3456"),
        ("9007199254740993.2500", "$9,007,199,254,740,993.2500"),
    ] {
        let args = fluent_args!(amount = amount);
        for result in [
            eager.try_format(Some("en-US"), "money", Some(&args)),
            lazy.try_format(Some("en-US"), "money", Some(&args)),
            prepared.try_format(Some("en-US"), "money", Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected);
        }
    }
}

#[test]
fn impossible_direct_formatter_compositions_fail_at_admission() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        r#"value = { NUMBER(PERCENT($n)) }"#,
        r#"value = { PERCENT(CURRENCY($n, currency: "USD")) }"#,
        r#"value = { CURRENCY(NUMBER($n), currency: "USD") }"#,
        r#"value = { NUMBER(NUMBER($n), style: "currency", currency: "USD") }"#,
        r#"value = { PERCENT(DATETIME($n)) }"#,
        r#"value = { NUMBER(DATETIME($n)) }"#,
    ] {
        let source = format!("{source}\n");
        assert!(
            matches!(
                build_fluent_bundle("en", &source),
                Err(BundleBuildError::InvalidNumber { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", &source),
                Err(BundleBuildError::InvalidNumber { .. })
            ),
            "{source}"
        );
    }
    let source = "value = { DATETIME(PERCENT($n)) }\n";
    assert!(matches!(
        build_fluent_bundle("en", source),
        Err(BundleBuildError::InvalidDateTime { .. })
    ));
    assert!(matches!(
        extract_locale_entry_schemas("en", source),
        Err(BundleBuildError::InvalidDateTime { .. })
    ));
    for source in [
        "value = { NUMBER(NUMBER($n)) }\n",
        "value = { PERCENT(NUMBER($n)) }\n",
        "value = { DATETIME(NUMBER($n)) }\n",
        "value = { DATETIME(DATETIME($n)) }\n",
    ] {
        assert!(build_fluent_bundle("en", source).is_ok(), "{source}");
        assert!(
            extract_locale_entry_schemas("en", source).is_ok(),
            "{source}"
        );
    }
}

#[test]
fn failed_formatters_do_not_return_partial_messages_or_fall_through_to_other_locales() {
    const EN: &str = r#"
number = Fallback { $n }
date = Fallback { $n }
money = Fallback { $n }
percent = Fallback { $n }
field = Field
    .label = Fallback { $n }
missing = Missing only in primary
"#;
    const DE: &str = r#"
number = Prefix { NUMBER($n) } suffix
date = Prefix { DATETIME($n) } suffix
money = Prefix { CURRENCY($n, currency: "USD") } suffix
percent = Prefix { PERCENT($n) } suffix
field = Field
    .label = Prefix { NUMBER($n) } suffix
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", EN), ("de", DE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(n = "invalid");
    for key in ["number", "date", "money", "percent"] {
        for result in [
            eager.try_format(Some("de"), key, Some(&args)),
            lazy.try_format(Some("de"), key, Some(&args)),
            prepared.try_format(Some("de"), key, Some(&args)),
        ] {
            if key == "date" {
                assert!(matches!(
                    result,
                    Err(I18nError::DateTimeFormattingFailed { .. })
                ));
            } else {
                assert!(matches!(
                    result,
                    Err(I18nError::NumericFormattingFailed { .. })
                ));
            }
        }
        assert_eq!(
            eager.format(Some("de"), key, Some(&args), "terminal fallback"),
            "terminal fallback"
        );
    }
    for result in [
        eager.try_format_attribute(Some("de"), "field", "label", Some(&args)),
        lazy.try_format_attribute(Some("de"), "field", "label", Some(&args)),
        prepared.try_format_attribute(Some("de"), "field", "label", Some(&args)),
    ] {
        assert!(matches!(
            result,
            Err(I18nError::NumericFormattingFailed { .. })
        ));
    }
    assert_eq!(
        prepared.try_format(Some("de"), "missing", None).unwrap(),
        "Missing only in primary"
    );
    let valid = fluent_args!(n = 1);
    assert_eq!(
        prepared
            .try_format(Some("de"), "number", Some(&valid))
            .unwrap()
            .replace(['\u{2068}', '\u{2069}'], ""),
        "Prefix 1 suffix"
    );
}

#[test]
fn exact_dimension_scale_boundaries_distinguish_rust_from_intl() {
    const SOURCE: &str = r#"
money = { CURRENCY($n, currency: "USD") }
percent = { PERCENT($n) }
percent-floor = { PERCENT($n, minimumFractionDigits: 2) }
percent-max = { PERCENT($n, maximumFractionDigits: 3) }
percent-literal = { PERCENT(0.1250) }
percent-nested = { PERCENT(NUMBER($n, minimumFractionDigits: 4)) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, n, expected) in [
        ("money", "12.3400", "$12.3400"),
        ("money", "12", "$12"),
        ("percent", "0.1250", "12.50%"),
        ("percent-floor", "0.125678", "12.5678%"),
        ("percent-max", "0.12000", "12.000%"),
        ("percent-max", "0.1250", "12.50%"),
        ("percent-max", "0.125678", "12.568%"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{key}: {n}");
        }
    }
    let args = fluent_args!(n = 0.125);
    for key in ["percent-literal", "percent-nested"] {
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), "12.50%", "{key}");
        }
    }
    // Intl supports at most 100 fractional digits; Rust's exact decimal
    // domain can represent a wider scale without implicit rounding.
    for scale in [100, 101] {
        let amount = format!("0.{}1", "0".repeat(scale - 1));
        let ratio = format!("0.{}1", "0".repeat(scale + 1));
        let money = format!("${amount}");
        let percent = format!("{amount}%");
        let money_args = fluent_args!(n = amount.as_str());
        let percent_args = fluent_args!(n = ratio.as_str());
        for (key, args, expected) in [
            ("money", &money_args, money.as_str()),
            ("percent", &percent_args, percent.as_str()),
        ] {
            for result in [
                eager.try_format(Some("en-US"), key, Some(args)),
                lazy.try_format(Some("en-US"), key, Some(args)),
                prepared.try_format(Some("en-US"), key, Some(args)),
            ] {
                assert_eq!(result.unwrap(), expected, "{key}: scale {scale}");
            }
        }
    }
}

#[test]
fn percent_numeric_operands_share_safe_integer_bounds_but_exact_strings_do_not() {
    const SOURCE: &str = r#"
value = { PERCENT($n) }
alias = { NUMBER($n, style: "percent") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for key in ["value", "alias"] {
        let safe = fluent_args!(n = 9_007_199_254_740_991.0);
        let exact = fluent_args!(n = "9007199254740992");
        for (args, expected) in [
            (&safe, "900,719,925,474,099,100%"),
            (&exact, "900,719,925,474,099,200%"),
        ] {
            for result in [
                eager.try_format(Some("en-US"), key, Some(args)),
                lazy.try_format(Some("en-US"), key, Some(args)),
                prepared.try_format(Some("en-US"), key, Some(args)),
            ] {
                assert_eq!(result.unwrap(), expected, "{key}");
            }
        }
        for n in [9_007_199_254_740_992.0, -9_007_199_254_740_992.0] {
            let args = fluent_args!(n = n);
            for result in [
                eager.try_format(Some("en-US"), key, Some(&args)),
                lazy.try_format(Some("en-US"), key, Some(&args)),
                prepared.try_format(Some("en-US"), key, Some(&args)),
            ] {
                assert!(
                    matches!(result, Err(I18nError::NumericFormattingFailed { .. })),
                    "{key}: {n}"
                );
            }
        }
    }
    // Values outside Fluent's general operand precision fail at argument
    // admission, before any registered display function can run.
    let tiny = fluent_args!(n = 1e-20);
    for key in ["value", "alias"] {
        for result in [
            eager.try_format(Some("en-US"), key, Some(&tiny)),
            lazy.try_format(Some("en-US"), key, Some(&tiny)),
            prepared.try_format(Some("en-US"), key, Some(&tiny)),
        ] {
            assert!(matches!(
                result,
                Err(I18nError::InvalidNumericArgument { .. })
            ));
        }
    }
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { PERCENT(9007199254740992) }\n",
        "value = { PERCENT(-9007199254740992) }\n",
    ] {
        assert!(matches!(
            build_fluent_bundle("en", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
    }
    assert!(build_fluent_bundle("en", "value = { PERCENT(\"9007199254740992\") }\n").is_ok());
}

#[test]
fn shared_number_dimension_styles_preserve_exact_display() {
    const SOURCE: &str = r#"
money = { NUMBER($n, style: "currency", currency: "USD") }
money-direct = { CURRENCY($n, currency: "USD") }
ratio = { NUMBER($n, style: "percent", maximumFractionDigits: 2) }
ratio-direct = { PERCENT($n, maximumFractionDigits: 2) }
nested = { NUMBER(NUMBER($n, minimumFractionDigits: 4), style: "percent") }
decimal = { NUMBER($n, style: "decimal") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE), ("de-DE", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for locale in ["en-US", "de-DE"] {
        for (alias, direct, values) in [
            (
                "money",
                "money-direct",
                &["9007199254740993.2500", "-12.3400", "00012.3400"][..],
            ),
            (
                "ratio",
                "ratio-direct",
                &["0.12505", "-0.12505", "-0.00004", "0.99995"][..],
            ),
        ] {
            for n in values {
                let args = fluent_args!(n = *n);
                let expected = prepared
                    .try_format(Some(locale), direct, Some(&args))
                    .unwrap();
                for result in [
                    eager.try_format(Some(locale), alias, Some(&args)),
                    lazy.try_format(Some(locale), alias, Some(&args)),
                    prepared.try_format(Some(locale), alias, Some(&args)),
                ] {
                    assert_eq!(result.unwrap(), expected, "{locale}: {alias}: {n}");
                }
            }
        }
        let numeric = fluent_args!(n = 0.125);
        let exact = fluent_args!(n = "0.1250");
        let expected = prepared
            .try_format(Some(locale), "ratio-direct", Some(&exact))
            .unwrap();
        for key in ["ratio", "nested"] {
            for result in [
                eager.try_format(Some(locale), key, Some(&numeric)),
                lazy.try_format(Some(locale), key, Some(&numeric)),
                prepared.try_format(Some(locale), key, Some(&numeric)),
            ] {
                let expected = if key == "ratio" {
                    prepared
                        .try_format(Some(locale), "ratio-direct", Some(&numeric))
                        .unwrap()
                } else {
                    expected.clone()
                };
                assert_eq!(result.unwrap(), expected, "{locale}: {key}");
            }
        }
    }
    let amount = fluent_args!(n = "9007199254740993.2500");
    let ratio = fluent_args!(n = "-0.12505");
    assert_eq!(
        prepared
            .try_format(Some("en-US"), "money", Some(&amount))
            .unwrap(),
        "$9,007,199,254,740,993.2500"
    );
    assert_eq!(
        prepared
            .try_format(Some("en-US"), "ratio", Some(&ratio))
            .unwrap(),
        "-12.51%"
    );
    let number = fluent_args!(n = 1.25);
    assert_eq!(
        prepared
            .try_format(Some("en-US"), "decimal", Some(&number))
            .unwrap(),
        "1.25"
    );
}

#[test]
fn currency_display_modes_preserve_exact_amounts_and_alias_parity() {
    use rustok_ui_i18n::UiCurrencyDisplay;

    const SOURCE: &str = r#"
symbol = { CURRENCY($amount, currency: "CAD", currencyDisplay: "symbol") }
narrow = { CURRENCY($amount, currency: "CAD", currencyDisplay: "narrowSymbol") }
name = { CURRENCY($amount, currency: "USD", currencyDisplay: "name") }
alias = { NUMBER($amount, style: "currency", currency: "USD", currencyDisplay: "name") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, amount, expected, code, display) in [
        (
            "symbol",
            "12.3400",
            "CA$12.3400",
            "CAD",
            UiCurrencyDisplay::Symbol,
        ),
        (
            "narrow",
            "12.3400",
            "$12.3400",
            "CAD",
            UiCurrencyDisplay::NarrowSymbol,
        ),
        ("name", "1", "1 US dollar", "USD", UiCurrencyDisplay::Name),
        (
            "name",
            "2.00",
            "2.00 US dollars",
            "USD",
            UiCurrencyDisplay::Name,
        ),
        (
            "alias",
            "9007199254740993.2500",
            "9,007,199,254,740,993.2500 US dollars",
            "USD",
            UiCurrencyDisplay::Name,
        ),
    ] {
        let direct = UiCurrencyFormatter::new_with_display("en-US", display)
            .unwrap()
            .format(amount, code)
            .unwrap();
        assert_eq!(direct, expected, "{key}");
        let args = fluent_args!(amount = amount);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(
                result.unwrap().replace(['\u{2068}', '\u{2069}'], ""),
                expected,
                "{key}"
            );
        }
    }
}

#[test]
fn dimension_signs_and_percent_grouping_share_portable_vectors() {
    const SOURCE: &str = r#"
auto = { PERCENT($n, maximumFractionDigits: 2, signDisplay: "auto") }
always = { PERCENT($n, maximumFractionDigits: 2, signDisplay: "always") }
never = { PERCENT($n, maximumFractionDigits: 2, signDisplay: "never") }
except-zero = { PERCENT($n, maximumFractionDigits: 2, signDisplay: "exceptZero") }
negative = { PERCENT($n, maximumFractionDigits: 2, signDisplay: "negative") }
ungrouped = { NUMBER($n, style: "percent", useGrouping: 0) }
grouped = { PERCENT($n, useGrouping: "true") }
money-always = { CURRENCY($n, currency: "USD", signDisplay: "always") }
money-never = { NUMBER($n, style: "currency", currency: "USD", signDisplay: "never") }
money-negative = { CURRENCY($n, currency: "USD", signDisplay: "negative") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, value, expected) in [
        ("auto", "-0.00001", "-0.00%"),
        ("always", "0.1250", "+12.50%"),
        ("always", "-0.00001", "-0.00%"),
        ("never", "-0.1250", "12.50%"),
        ("except-zero", "-0.00001", "0.00%"),
        ("except-zero", "0.1250", "+12.50%"),
        ("negative", "-0.00001", "0.00%"),
        ("negative", "-0.1250", "-12.50%"),
        ("ungrouped", "12345.1250", "1234512.50%"),
        ("grouped", "12345.1250", "1,234,512.50%"),
        ("money-always", "12.3400", "+$12.3400"),
        ("money-never", "-12.3400", "$12.3400"),
        ("money-negative", "-0.00", "$0.00"),
    ] {
        let args = fluent_args!(n = value);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{key}: {value}");
        }
    }
}

#[test]
fn unit_display_preserves_scale_and_plural_forms() {
    const SOURCE: &str = r#"
long = { UNIT($n, unit: "meter", unitDisplay: "long") }
short = { UNIT($n, unit: "meter", unitDisplay: "short") }
narrow = { UNIT($n, unit: "meter", unitDisplay: "narrow") }
alias = { NUMBER($n, style: "unit", unit: "meter", unitDisplay: "long") }
signed = { UNIT($n, unit: "meter", signDisplay: "always") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, value, expected) in [
        ("long", "1", "1 meter"),
        ("long", "2.00", "2.00 meters"),
        ("short", "12345.6700", "12,345.6700 m"),
        ("narrow", "2", "2m"),
        (
            "alias",
            "9007199254740993.2500",
            "9,007,199,254,740,993.2500 meters",
        ),
        ("signed", "2.00", "+2.00 m"),
    ] {
        let args = fluent_args!(n = value);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(
                result.unwrap().replace(['\u{2068}', '\u{2069}'], ""),
                expected,
                "{key}"
            );
        }
    }
    let args = fluent_args!(n = 2);
    assert_eq!(
        prepared
            .try_format(Some("en-US"), "long", Some(&args))
            .unwrap(),
        "2 meters"
    );
}

#[test]
fn unit_catalog_admission_rejects_unsupported_options_and_compositions() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        r#"value = { UNIT($n) }"#,
        r#"value = { UNIT($n, unit: "unknown") }"#,
        r#"value = { UNIT($n, unit: "meter", unitDisplay: "invalid") }"#,
        r#"value = { UNIT($n, unit: "meter", maximumFractionDigits: 2) }"#,
        r#"value = { NUMBER(UNIT($n, unit: "meter")) }"#,
        "value = { UNIT($n, unit: \"meter\") ->\n   *[other] other\n}\n",
    ] {
        assert!(matches!(
            build_fluent_bundle("en-US", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en-US", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
    }
}

#[test]
fn relative_time_supports_numeric_auto_widths_and_fractional_values() {
    const SOURCE: &str = r#"
auto = { RELATIVETIME($n, unit: "day", numeric: "auto") }
always = { RELATIVETIME($n, unit: "day") }
short = { RELATIVETIME($n, unit: "hour", style: "short") }
narrow = { RELATIVETIME($n, unit: "hour", style: "narrow") }
quarter = { RELATIVETIME($n, unit: "quarter") }
literal = { RELATIVETIME(-1.00, unit: "day", numeric: "auto") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, value, expected) in [
        ("auto", -1.0, "yesterday"),
        ("auto", 0.0, "today"),
        ("auto", 1.0, "tomorrow"),
        ("always", 1.0, "in 1 day"),
        ("always", -3.0, "3 days ago"),
        ("always", 1.5, "in 1.5 days"),
        ("always", -0.0, "0 days ago"),
        ("short", 2.0, "in 2 hr."),
        ("narrow", -2.0, "2h ago"),
        ("quarter", 2.0, "in 2 quarters"),
        ("literal", 0.0, "yesterday"),
    ] {
        let args = fluent_args!(n = value);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(
                result.unwrap().replace(['\u{2068}', '\u{2069}'], ""),
                expected,
                "{key}: {value}"
            );
        }
    }
}

#[test]
fn relative_time_rejects_invalid_options_and_selectors() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        r#"value = { RELATIVETIME($n) }"#,
        r#"value = { RELATIVETIME($n, unit: "meter") }"#,
        r#"value = { RELATIVETIME($n, unit: "day", numeric: "invalid") }"#,
        r#"value = { RELATIVETIME($n, unit: "day", style: "invalid") }"#,
        r#"value = { RELATIVETIME("1", unit: "day") }"#,
        r#"value = { RELATIVETIME(0.0001, unit: "day") }"#,
        r#"value = { NUMBER(RELATIVETIME($n, unit: "day")) }"#,
        "value = { RELATIVETIME($n, unit: \"day\") ->\n   *[other] other\n}\n",
    ] {
        assert!(matches!(
            build_fluent_bundle("en-US", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en-US", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
    }
}

#[test]
fn list_display_handles_empty_single_and_localized_conjunctions() {
    const SOURCE: &str = r#"
empty = { LIST() }
single = { LIST($a) }
and = { LIST($a, $b, $c) }
or = { LIST($a, $b, type: "disjunction") }
unit = { LIST($a, $b, type: "unit", style: "short") }
short = { LIST($a, $b, style: "short") }
narrow = { LIST($a, $b, style: "narrow") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE), ("es", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(a = "A", b = "B", c = "C");
    for (key, expected) in [
        ("empty", ""),
        ("single", "A"),
        ("and", "A, B, and C"),
        ("or", "A or B"),
        ("unit", "A, B"),
        ("short", "A & B"),
        ("narrow", "A, B"),
    ] {
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(
                result.unwrap().replace(['\u{2068}', '\u{2069}'], ""),
                expected,
                "{key}"
            );
        }
    }
    let args = fluent_args!(a = "España", b = "Italia");
    assert_eq!(
        prepared
            .try_format(Some("es"), "short", Some(&args))
            .unwrap()
            .replace(['\u{2068}', '\u{2069}'], ""),
        "España e Italia"
    );
}

#[test]
fn list_admission_rejects_non_text_and_invalid_options() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        r#"value = { LIST(1) }"#,
        r#"value = { LIST("a", type: "invalid") }"#,
        r#"value = { LIST("a", style: "invalid") }"#,
        r#"value = { LIST(NUMBER($n)) }"#,
        r#"value = { NUMBER(LIST("1")) }"#,
        "value = { LIST(\"a\") ->\n   *[other] other\n}\n",
    ] {
        assert!(matches!(
            build_fluent_bundle("en-US", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en-US", source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
    }
}
