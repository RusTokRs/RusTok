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
    for value in [
        "", "-", ".5", "1.", " 12", "12 ", "1e32767", "NaN", "Inf", "1,000", "١٢", "+1", "1.2.3",
    ] {
        assert_eq!(
            formatter.format(value),
            Err(DecimalFormatError::InvalidDecimal)
        );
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
    let rendered = messages
        .try_format(Some("en"), "items", Some(&args))
        .expect("message");
    assert_eq!(
        rendered.replace(['\u{2068}', '\u{2069}'], ""),
        "1,234 items"
    );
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
    for (locale, expected) in [
        ("en", "1,234.50"),
        ("de-DE", "1.234,50"),
        ("bn", "১,২৩৪.৫০"),
    ] {
        for result in [
            eager.try_format(Some(locale), "amount", Some(&args)),
            lazy.try_format(Some(locale), "amount", Some(&args)),
            prepared.try_format(Some(locale), "amount", Some(&args)),
        ] {
            assert_eq!(
                result
                    .expect("localized amount")
                    .replace(['\u{2068}', '\u{2069}'], ""),
                expected
            );
        }
    }
    assert_eq!(eager.t(Some("de"), "missing", "fallback"), "fallback");
    assert_eq!(
        eager.try_format(Some("de"), "plain", Some(&args)).unwrap(),
        "1.234,5"
    );
    assert_eq!(
        eager
            .try_format(Some("de"), "ungrouped", Some(&args))
            .unwrap(),
        "001234,5"
    );
    let args = fluent_args!(count = 1);
    assert_eq!(
        eager.try_format(Some("en"), "items", Some(&args)).unwrap(),
        "one"
    );
    let args = fluent_args!(count = 1234);
    assert_eq!(
        eager
            .try_format(Some("en"), "items", Some(&args))
            .unwrap()
            .replace(['\u{2068}', '\u{2069}'], ""),
        "1,234 items"
    );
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
            assert!(matches!(
                result,
                Err(I18nError::InvalidNumericArgument { .. })
            ));
        }
        assert_eq!(
            eager.format(Some("en"), "items", Some(&args), "fallback"),
            "fallback"
        );
    }
}

#[test]
fn unsupported_or_unsafe_number_options_fail_at_ingestion() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { NUMBER($n, minimumFractionDigits: 999999999) }\n",
        "value = { NUMBER($n, style: \"currency\") }\n",
        "value = { NUMBER($n, maximumFractionDigits: 20) }\n",
        "value = { NUMBER($n, minimumFractionDigits: 3, maximumFractionDigits: 2) }\n",
        "value = { NUMBER($n, minimumSignificantDigits: 3, maximumSignificantDigits: 2) }\n",
        "value = { NUMBER($n, minimumSignificantDigits: 0) }\n",
        "value = { NUMBER($n, maximumSignificantDigits: 22) }\n",
        "value = { NUMBER($n, minimumFractionDigits: 2, maximumSignificantDigits: 3) }\n",
        "value = { NUMBER($n, minimumIntegerDigits: 0) }\n",
        "value = { 0.0000000000000000000000001 }\n",
        "value = ok\n    .label = { NUMBER($n, useGrouping: \"invalid\") }\n",
        "-term = { NUMBER($n, minimumFractionDigits: 20) }\nvalue = { -term }\n",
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
fn number_rounding_updates_display_and_plural_operands_together() {
    const SOURCE: &str = r#"
rounded = { NUMBER($n, maximumFractionDigits: 0) }
amount = { NUMBER($n, minimumFractionDigits: 2, maximumFractionDigits: 2) }
literal = { NUMBER(1.235, maximumFractionDigits: 2) }
items = { NUMBER($n, maximumFractionDigits: 0) ->
    [one] one
   *[other] other
}
scaled = { NUMBER($n, minimumFractionDigits: 2, maximumFractionDigits: 2) ->
    [one] one
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog");

    for (n, key, expected) in [
        (2.5, "rounded", "3"),
        (-2.5, "rounded", "-3"),
        (1.005, "amount", "1.01"),
        (1.2, "amount", "1.20"),
        (0.6, "items", "one"),
        (1.5, "items", "other"),
        (1.0, "scaled", "other"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            assert_eq!(
                result
                    .expect("rounded message")
                    .replace(['\u{2068}', '\u{2069}'], ""),
                expected,
            );
        }
    }
    assert_eq!(
        eager.try_format(Some("en"), "literal", None).unwrap(),
        "1.24"
    );
    let args = fluent_args!(n = 1234.567);
    assert_eq!(
        eager.try_format(Some("de"), "amount", Some(&args)).unwrap(),
        "1.234,57"
    );
}

#[test]
fn significant_digits_handle_carry_zero_and_small_decimals() {
    const SOURCE: &str = r#"
max = { NUMBER($n, maximumSignificantDigits: 2) }
min = { NUMBER($n, minimumSignificantDigits: 3, maximumSignificantDigits: 3) }
category = { NUMBER($n, maximumSignificantDigits: 1) ->
    [one] one
   *[other] other
}
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    for (key, n, expected) in [
        ("max", 1234.0, "1,200"),
        ("max", 9.99, "10"),
        ("max", 0.01234, "0.012"),
        ("min", 0.0, "0.00"),
        ("min", 9.999, "10.0"),
        ("min", 0.004, "0.00400"),
        ("category", 1.4, "one"),
    ] {
        let args = fluent_args!(n = n);
        assert_eq!(
            messages
                .try_format(Some("en"), key, Some(&args))
                .expect("number")
                .replace(['\u{2068}', '\u{2069}'], ""),
            expected,
        );
    }
}

#[test]
fn number_callback_failures_are_not_successful_partial_translations() {
    const SOURCE: &str = r#"
value = { NUMBER($n) }
selector = { NUMBER($n) ->
    [one] one
   *[other] other
}
overflow = { NUMBER($n, minimumSignificantDigits: 21) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog");
    let wrong_type = fluent_args!(n = "not a number");
    let too_precise = fluent_args!(n = 0.0000000000000000001);
    for (key, args) in [
        ("value", &wrong_type),
        ("selector", &wrong_type),
        ("overflow", &too_precise),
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
    // The scope must not poison a subsequent successful call.
    let valid = fluent_args!(n = 2);
    assert_eq!(
        eager.try_format(Some("en"), "value", Some(&valid)).unwrap(),
        "2"
    );
}

#[test]
fn ftl_numeric_literals_must_preserve_their_decimal_value() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    for source in [
        "value = { 9007199254740993 }\n",
        "value = { 18446744073709551616 }\n",
        "value = { -18446744073709551616 }\n",
        "value = { 1000000000000000100 }\n",
        "value = { -1000000000000000100 }\n",
        "value = { NUMBER(1.0000000000000001) }\n",
        "value = { NUMBER($n, maximumFractionDigits: 2.0000000000000001) }\n",
        "value = { NUMBER(0.1234567890123456789, style: \"percent\") }\n",
        "value = { $n ->\n    [9007199254740993] wrong\n   *[other] other\n}\n",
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

    const SOURCE: &str = "scaled = { 1.00 }\nlarge = { 9007199254740992 }\nordinary = { 0.1 }\n";
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages.prepare().unwrap();
    assert_eq!(
        prepared.try_format(Some("en"), "scaled", None).unwrap(),
        "1.00"
    );
    assert_eq!(
        prepared.try_format(Some("en"), "large", None).unwrap(),
        "9,007,199,254,740,992"
    );
    assert_eq!(
        prepared.try_format(Some("en"), "ordinary", None).unwrap(),
        "0.1"
    );
}

#[test]
fn maximum_fraction_digits_clamps_inherited_scale_without_erasing_it() {
    const SOURCE: &str = r#"
kept = { NUMBER(1.00, maximumFractionDigits: 3) }
clamped = { NUMBER(1.000, maximumFractionDigits: 1) }
minimum-floor = { NUMBER(1.00, minimumFractionDigits: 1) }
minimum-extended = { NUMBER(1.0, minimumFractionDigits: 3) }
minimum-clamped = { NUMBER(1.000, minimumFractionDigits: 0, maximumFractionDigits: 1) }
nested-floor = { NUMBER(NUMBER($n, minimumFractionDigits: 3), minimumFractionDigits: 1) }
minimum-plural = { NUMBER(1.00, minimumFractionDigits: 0) ->
    [one] one
   *[other] other
}
nested = { NUMBER(NUMBER($n, minimumFractionDigits: 2), maximumFractionDigits: 3) }
plural = { NUMBER(1.00, maximumFractionDigits: 3) ->
    [one] one
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("valid catalog");
    let args = fluent_args!(n = 1);
    for (key, expected) in [
        ("kept", "1.00"),
        ("clamped", "1.0"),
        ("minimum-floor", "1.00"),
        ("minimum-extended", "1.000"),
        ("minimum-clamped", "1.0"),
        ("nested-floor", "1.000"),
        ("minimum-plural", "other"),
        ("nested", "1.00"),
        ("plural", "other"),
    ] {
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            assert_eq!(result.expect("formatted value"), expected, "{key}");
        }
    }
}

#[test]
fn exact_numeric_variants_match_value_independently_of_formatting_options() {
    const SOURCE: &str = r#"
scaled = { NUMBER($n, minimumFractionDigits: 2) ->
    [1] exact
    [one] category
   *[other] other
}
literal-scale = { $n ->
    [1.00] exact
   *[other] other
}
grouping = { NUMBER($n, useGrouping: "false", minimumIntegerDigits: 4) ->
    [1] exact
   *[other] other
}
ordinal = { NUMBER($n, type: "ordinal") ->
    [1] exact
    [two] second
   *[other] other
}
nested = { NUMBER(NUMBER($n, minimumFractionDigits: 2), maximumFractionDigits: 0) ->
    [1] exact
   *[other] other
}
negative = { NUMBER($n, minimumFractionDigits: 2) ->
    [-1] exact
   *[other] other
}
zero = { NUMBER($n, minimumFractionDigits: 2) ->
    [0] exact
   *[other] other
}
category = { NUMBER($n, minimumFractionDigits: 2) ->
    [one] one
   *[other] other
}
order = { $n ->
    [one] category
    [1] exact
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("valid catalog");
    for (key, n, expected) in [
        ("scaled", 1.0, "exact"),
        ("scaled", 2.0, "other"),
        ("literal-scale", 1.0, "exact"),
        ("grouping", 1.0, "exact"),
        ("ordinal", 1.0, "exact"),
        ("ordinal", 2.0, "second"),
        ("nested", 1.4, "exact"),
        ("negative", -1.0, "exact"),
        ("zero", -0.0, "exact"),
        ("category", 1.0, "other"),
        ("order", 1.0, "category"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
            prepared.for_locale(Some("en")).try_format(key, Some(&args)),
            lazy.for_locale(Some("en")).try_format(key, Some(&args)),
        ] {
            assert_eq!(
                result.expect("numeric selector"),
                expected,
                "{key} with {n}"
            );
        }
    }
}

#[test]
fn duplicate_select_keys_fail_all_catalog_admission_paths() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    for source in [
        "value = { $n ->\n    [1] first\n    [1.00] shadowed\n   *[other] other\n}\n",
        "value = { $n ->\n    [-0] first\n    [0.0] shadowed\n   *[other] other\n}\n",
        "value = { $n ->\n    [one] first\n    [one] shadowed\n   *[other] other\n}\n",
        "value = { $n ->\n    [one] first\n   *[one] shadowed\n}\n",
        "value = ok\n    .label = { $n ->\n        [2] first\n        [2.0] shadowed\n       *[other] other\n    }\n",
    ] {
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::DuplicateVariantKey { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::DuplicateVariantKey { .. })
            ),
            "{source}"
        );
        let report = rustok_ui_i18n::build_fluent_catalog_report(&[("en", source)]);
        assert!(report.catalog().is_empty());
        assert!(
            matches!(
                report.diagnostics(),
                [BundleBuildError::DuplicateVariantKey { .. }]
            ),
            "{source}"
        );
    }
}

#[test]
fn distinct_select_keys_and_independent_select_expressions_remain_valid() {
    const SOURCE: &str = r#"
value = { $n ->
    [1.00] exact
    [one] category
   *[other] other
}
second = { $n ->
    [1] exact again
    [-1] negative
   *[other] other
}
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages.prepare().expect("distinct keys");
    let args = fluent_args!(n = 1);
    assert_eq!(
        prepared
            .try_format(Some("en"), "value", Some(&args))
            .unwrap(),
        "exact"
    );
    assert_eq!(
        prepared
            .try_format(Some("en"), "second", Some(&args))
            .unwrap(),
        "exact again"
    );
}

#[test]
fn signed_zero_is_a_valid_zero_fraction_precision_but_not_positive_precision() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    const SOURCE: &str = r#"
round = { NUMBER($n, maximumFractionDigits: -0) }
minimum = { NUMBER($n, minimumFractionDigits: -0) }
nested = { NUMBER(NUMBER($n, minimumFractionDigits: 2), maximumFractionDigits: -0) }
plural = { NUMBER($n, maximumFractionDigits: -0) ->
    [one] one
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("signed zero is zero precision");

    for (key, n, expected) in [
        ("round", 1.6, "2"),
        ("minimum", 1.25, "1.25"),
        ("nested", 1.4, "1"),
        ("plural", 1.4, "one"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some("en"), key, Some(&args)),
            lazy.try_format(Some("en"), key, Some(&args)),
            prepared.try_format(Some("en"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{key}");
        }
    }

    for source in [
        "value = { NUMBER($n, minimumIntegerDigits: -0) }\n",
        "value = { NUMBER($n, minimumSignificantDigits: -0) }\n",
        "value = { NUMBER($n, maximumSignificantDigits: -0) }\n",
        "value = { NUMBER($n, maximumFractionDigits: -1) }\n",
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
}

#[test]
fn vendored_fluent_plural_resolution_reports_invalid_operands_without_panicking() {
    use fluent_bundle::resolver::ResolverError;
    use fluent_bundle::types::{FluentNumber, FluentNumberOptions};
    use fluent_bundle::{FluentArgs, FluentBundle, FluentError, FluentResource, FluentValue};

    const SOURCE: &str = "items = { $count ->\n    [one] one\n   *[other] other\n}\n";
    let resource = FluentResource::try_new(SOURCE.to_string()).expect("valid resource");
    let mut bundle: FluentBundle<FluentResource> = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_resource(resource)
        .expect("resource registration");
    let message = bundle.get_message("items").expect("message");
    let pattern = message.value().expect("message value");

    for number in [
        FluentNumber::new(1e-30, FluentNumberOptions::default()),
        FluentNumber::new(
            1.0,
            FluentNumberOptions {
                minimum_fraction_digits: Some(usize::MAX),
                ..Default::default()
            },
        ),
    ] {
        let mut args = FluentArgs::new();
        args.set("count", FluentValue::Number(number));
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(pattern, Some(&args), &mut errors);
        assert!(
            errors.iter().any(|error| matches!(
                error,
                FluentError::ResolverError(ResolverError::InvalidNumber)
            )),
            "invalid plural operands must produce a typed resolver error"
        );
    }
}

#[test]
fn plural_rules_preserve_visible_scale_and_source_locale() {
    const SOURCE: &str = r#"
cardinal = { $n ->
    [zero] zero
    [one] one
    [two] two
    [few] few
    [many] many
   *[other] other
}
scaled = { NUMBER($n, minimumFractionDigits: 2) ->
    [one] one
    [few] few
    [many] many
   *[other] other
}
ordinal = { NUMBER($n, type: "ordinal") ->
    [one] one
    [two] two
    [few] few
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[
        ("en", SOURCE),
        ("ru", SOURCE),
        ("ar", SOURCE),
        ("ja", SOURCE),
        ("und", SOURCE),
    ];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (locale, key, n, expected) in [
        ("en", "ordinal", 22.0, "two"),
        ("en", "ordinal", -23.0, "few"),
        ("en", "ordinal", 11.0, "other"),
        ("en", "scaled", 1.0, "other"),
        ("ru", "cardinal", 21.0, "one"),
        ("ru", "cardinal", -22.0, "few"),
        ("ru", "cardinal", 11.0, "many"),
        ("ru", "scaled", 1.0, "other"),
        ("ar", "cardinal", 0.0, "zero"),
        ("ar", "cardinal", 2.0, "two"),
        ("ar", "cardinal", 7.0, "few"),
        ("ar", "cardinal", 15.0, "many"),
        ("ja", "cardinal", 1.0, "other"),
        ("und", "cardinal", 1.0, "one"),
        ("de", "ordinal", 22.0, "two"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some(locale), key, Some(&args)),
            lazy.try_format(Some(locale), key, Some(&args)),
            prepared.try_format(Some(locale), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{locale} {key} {n}");
        }
    }
}

#[test]
fn raw_plural_resolution_reports_unnormalized_rounding_options() {
    use fluent_bundle::resolver::ResolverError;
    use fluent_bundle::types::{FluentNumber, FluentNumberOptions};
    use fluent_bundle::{FluentArgs, FluentBundle, FluentError, FluentResource};

    let resource = FluentResource::try_new(
        "value = { $n ->\n    [one] one\n   *[other] other\n}\n".to_string(),
    )
    .unwrap();
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle.add_resource(resource).unwrap();
    let pattern = bundle.get_message("value").unwrap().value().unwrap();
    let mut args = FluentArgs::new();
    args.set(
        "n",
        FluentNumber::new(
            1.4,
            FluentNumberOptions {
                maximum_fraction_digits: Some(0),
                ..Default::default()
            },
        ),
    );
    let mut errors = Vec::new();
    let _ = bundle.format_pattern(pattern, Some(&args), &mut errors);
    assert!(errors.iter().any(|error| matches!(
        error,
        FluentError::ResolverError(ResolverError::InvalidNumber)
    )));
}

#[test]
fn raw_resolver_rejects_lossy_literals_and_numeric_only_selector_bypasses() {
    use fluent_bundle::resolver::ResolverError;
    use fluent_bundle::types::{FluentNumber, FluentNumberOptions};
    use fluent_bundle::{FluentArgs, FluentBundle, FluentError, FluentResource};

    const SOURCE: &str = r#"
literal = { 1.0000000000000001 }
key = { $n ->
    [1.0000000000000001] wrong
   *[other] other
}
exact = { $n ->
    [1] exact
   *[other] other
}
default-only = { $n ->
   *[other] other
}
valid = { $n ->
    [1.00] exact
   *[other] other
}
"#;
    let resource = FluentResource::try_new(SOURCE.to_string()).unwrap();
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle.add_resource(resource).unwrap();
    let mut args = FluentArgs::new();
    args.set("n", 1);
    for key in ["literal", "key"] {
        let pattern = bundle.get_message(key).unwrap().value().unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(pattern, Some(&args), &mut errors);
        assert!(
            errors.iter().any(|error| matches!(
                error,
                FluentError::ResolverError(ResolverError::InvalidNumber)
            )),
            "{key}"
        );
    }
    let pattern = bundle.get_message("valid").unwrap().value().unwrap();
    let mut errors = Vec::new();
    assert_eq!(
        bundle.format_pattern(pattern, Some(&args), &mut errors),
        "exact"
    );
    assert!(errors.is_empty());

    args.set(
        "n",
        FluentNumber::new(
            1.0,
            FluentNumberOptions {
                maximum_fraction_digits: Some(0),
                ..Default::default()
            },
        ),
    );
    for key in ["exact", "default-only"] {
        let pattern = bundle.get_message(key).unwrap().value().unwrap();
        let mut errors = Vec::new();
        let _ = bundle.format_pattern(pattern, Some(&args), &mut errors);
        assert!(
            errors.iter().any(|error| matches!(
                error,
                FluentError::ResolverError(ResolverError::InvalidNumber)
            )),
            "{key}"
        );
    }
}

#[test]
fn decimal_grouping_accepts_numeric_boolean_flags_without_changing_selection() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    const SOURCE: &str = r#"
off = { NUMBER($n, useGrouping: 0) }
on = { NUMBER($n, useGrouping: 1) }
signed-off = { NUMBER($n, useGrouping: -0) }
text-off = { NUMBER($n, useGrouping: "false") }
text-on = { NUMBER($n, useGrouping: "true") }
nested = { NUMBER(NUMBER($n, useGrouping: 0), useGrouping: 1) }
inherited = { NUMBER(NUMBER($n, useGrouping: 0)) }
selected = { NUMBER($n, useGrouping: 0) ->
    [1234] exact
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(n = 1234);
    for (locale, grouped) in [("en", "1,234"), ("de", "1.234")] {
        for (key, expected) in [
            ("off", "1234"),
            ("on", grouped),
            ("signed-off", "1234"),
            ("text-off", "1234"),
            ("text-on", grouped),
            ("nested", grouped),
            ("inherited", "1234"),
            ("selected", "exact"),
        ] {
            for result in [
                eager.try_format(Some(locale), key, Some(&args)),
                lazy.try_format(Some(locale), key, Some(&args)),
                prepared.try_format(Some(locale), key, Some(&args)),
            ] {
                assert_eq!(result.unwrap(), expected, "{locale} {key}");
            }
        }
    }
    for option in ["2", "-1", "0.5", "\"0\"", "\"1\""] {
        let source = format!("value = {{ NUMBER($n, useGrouping: {option}) }}\n");
        assert!(matches!(
            build_fluent_bundle("en", &source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en", &source),
            Err(BundleBuildError::InvalidNumber { .. })
        ));
    }
}

#[test]
fn raw_numeric_padding_limit_is_fatal_for_arguments_and_function_results() {
    use fluent_bundle::{
        FluentArgs, FluentBundle, FluentError, FluentResource, FluentValue,
        resolver::ResolverError,
        types::{FluentNumber, FluentNumberOptions},
    };
    use rustok_ui_i18n::MAX_FORMATTED_BYTES;

    const SOURCE: &str = "value = { $n }\ncallback = { PAD() }\nsafe = Safe\n";
    let number = |minimum| {
        FluentNumber::new(
            1.5,
            FluentNumberOptions {
                minimum_fraction_digits: Some(minimum),
                ..Default::default()
            },
        )
    };
    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    bundle
        .add_function("PAD", move |_, _| FluentValue::Number(number(usize::MAX)))
        .unwrap();
    bundle
        .add_resource(FluentResource::try_new(SOURCE.to_owned()).unwrap())
        .unwrap();

    let limit = MAX_FORMATTED_BYTES;
    let mut args = FluentArgs::new();
    let value = bundle.get_message("value").unwrap();
    let pattern = value.value().unwrap();
    // "1." plus exactly limit - 2 fractional digits fills the buffer.
    args.set("n", FluentValue::Number(number(limit - 2)));
    let mut errors = Vec::new();
    assert_eq!(
        bundle
            .format_pattern(pattern, Some(&args), &mut errors)
            .len(),
        limit
    );
    assert!(errors.is_empty());

    let expected =
        FluentError::ResolverError(ResolverError::OutputLimitExceeded { max_bytes: limit });
    for precision in [limit - 1, usize::MAX] {
        args.set("n", FluentValue::Number(number(precision)));
        errors.clear();
        assert_eq!(bundle.format_pattern(pattern, Some(&args), &mut errors), "");
        assert_eq!(errors, vec![expected.clone()]);
        errors.clear();
        let mut streamed = String::new();
        assert!(
            bundle
                .write_pattern(&mut streamed, pattern, Some(&args), &mut errors)
                .is_err()
        );
        assert_eq!(errors, vec![expected.clone()]);
    }
    errors.clear();
    let callback = bundle.get_message("callback").unwrap();
    assert_eq!(
        bundle.format_pattern(callback.value().unwrap(), None, &mut errors),
        ""
    );
    assert_eq!(errors, vec![expected]);

    errors.clear();
    let safe = bundle.get_message("safe").unwrap();
    assert_eq!(
        bundle.format_pattern(safe.value().unwrap(), None, &mut errors),
        "Safe"
    );
    assert!(errors.is_empty());
}

#[test]
fn declining_custom_formatter_cannot_bypass_raw_numeric_padding_limit() {
    use fluent_bundle::{
        FluentArgs, FluentBundle, FluentError, FluentResource, FluentValue,
        resolver::ResolverError,
        types::{FluentNumber, FluentNumberOptions},
    };
    use rustok_ui_i18n::MAX_FORMATTED_BYTES;

    let mut bundle = FluentBundle::new(vec!["en".parse().unwrap()]);
    let number = || {
        FluentNumber::new(
            1.5,
            FluentNumberOptions {
                minimum_fraction_digits: Some(usize::MAX),
                ..Default::default()
            },
        )
    };
    bundle
        .add_function("PAD", move |_, _| number().into())
        .unwrap();
    bundle
        .add_resource(
            FluentResource::try_new(
                "value = { $n }\ncallback = { PAD() }\ntext = { $text }\nmixed = before { $text } after\nplain = Plain text\nliteral = { 1.5 }\n"
                    .to_owned(),
            )
            .unwrap(),
        )
        .unwrap();
    let mut args = FluentArgs::new();
    args.set("n", number());
    args.set("text", "original");
    bundle.set_formatter(Some(|value, _| {
        if matches!(value, FluentValue::String(_)) {
            Some("custom".to_owned())
        } else {
            None
        }
    }));
    let expected = FluentError::ResolverError(ResolverError::OutputLimitExceeded {
        max_bytes: MAX_FORMATTED_BYTES,
    });
    for key in ["value", "callback"] {
        let message = bundle.get_message(key).unwrap();
        let pattern = message.value().unwrap();
        let mut errors = Vec::new();
        assert_eq!(bundle.format_pattern(pattern, Some(&args), &mut errors), "");
        assert_eq!(errors, vec![expected.clone()]);
        errors.clear();
        let mut output = String::new();
        assert!(
            bundle
                .write_pattern(&mut output, pattern, Some(&args), &mut errors)
                .is_err()
        );
        assert_eq!(errors, vec![expected.clone()]);
    }
    for (key, expected) in [
        ("text", "custom"),
        ("mixed", "before \\u{2068}custom\\u{2069} after"),
        ("plain", "Plain text"),
        ("literal", "1.5"),
    ] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        assert_eq!(
            bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors),
            expected
        );
        assert!(errors.is_empty());
    }
    // A formatter that handles the number is not using raw fraction padding.
    bundle.set_formatter(Some(|value, _| {
        matches!(value, FluentValue::Number(_)).then(|| "handled".to_owned())
    }));
    for key in ["value", "callback", "literal"] {
        let message = bundle.get_message(key).unwrap();
        let mut errors = Vec::new();
        assert_eq!(
            bundle.format_pattern(message.value().unwrap(), Some(&args), &mut errors),
            "handled"
        );
        assert!(errors.is_empty());
    }
}

#[test]
fn plural_categories_preserve_decimal_scale_across_cldr_locales() {
    const SOURCE: &str = r#"
category = { NUMBER($n, minimumFractionDigits: 0) ->
    [zero] zero
    [one] one
    [two] two
    [few] few
    [many] many
   *[other] other
}
scaled = { NUMBER($n, minimumFractionDigits: 2) ->
    [zero] zero
    [one] one
    [two] two
    [few] few
    [many] many
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[
        ("en", SOURCE),
        ("sl", SOURCE),
        ("lv", SOURCE),
        ("cy", SOURCE),
        ("pl", SOURCE),
        ("pt-PT", SOURCE),
        ("pt-BR", SOURCE),
    ];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (locale, key, n, expected) in [
        ("en", "category", 1.0001, "other"),
        ("en", "category", -1.0, "one"),
        ("sl", "scaled", 1.0, "few"),
        ("sl", "category", 2.0, "two"),
        ("sl", "category", 3.0, "few"),
        ("lv", "category", 0.0, "zero"),
        ("lv", "scaled", 0.11, "zero"),
        ("lv", "scaled", 0.21, "one"),
        ("cy", "category", 0.0, "zero"),
        ("cy", "category", 3.0, "few"),
        ("cy", "category", 6.0, "many"),
        ("pl", "category", 12.0, "many"),
        ("pl", "category", 22.0, "few"),
        ("pl", "scaled", 2.0, "other"),
        ("pt-PT", "category", 0.0, "other"),
        ("pt-BR", "category", 0.0, "one"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some(locale), key, Some(&args)),
            lazy.try_format(Some(locale), key, Some(&args)),
            prepared.try_format(Some(locale), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{locale} {key} {n}");
        }
    }
}

#[test]
fn decimal_number_uses_shared_safe_integer_boundary_before_and_after_rounding() {
    const SOURCE: &str = r#"
value = { NUMBER($n, useGrouping: "false") }
round = { NUMBER($n, maximumSignificantDigits: 3, useGrouping: "false") }
selector = { NUMBER($n) ->
    [9007199254740991] exact
   *[other] other
}
nested = { NUMBER(NUMBER($n, maximumSignificantDigits: 3)) }
raw = { $n }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, n, expected) in [
        ("value", 9_007_199_254_740_991.0, "9007199254740991"),
        ("value", -9_007_199_254_740_991.0, "-9007199254740991"),
        ("selector", 9_007_199_254_740_991.0, "exact"),
        ("round", 9_000_000_000_000_000.0, "9000000000000000"),
        ("value", 0.0000000000000000001, "0.0000000000000000001"),
        ("raw", 9_007_199_254_740_992.0, "9,007,199,254,740,992"),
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
    for (key, n) in [
        ("value", 9_007_199_254_740_992.0),
        ("value", -9_007_199_254_740_992.0),
        ("selector", 9_007_199_254_740_992.0),
        ("round", 9_007_199_254_740_991.0),
        ("round", -9_007_199_254_740_991.0),
        ("nested", 9_007_199_254_740_991.0),
    ] {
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
        assert_eq!(
            eager.format(Some("en-US"), key, Some(&args), "fallback"),
            "fallback"
        );
    }
}

#[test]
fn decimal_number_rejects_unsafe_integer_literals_at_catalog_admission() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for literal in [
        "9007199254740992",
        "-9007199254740992",
        "9007199254740993",
        "18446744073709551616",
        "0.00000000000000000001",
    ] {
        let source = format!("value = {{ NUMBER({literal}) }}\n");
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
    let source = "value = { NUMBER(9007199254740991, useGrouping: \"false\") }\n";
    assert!(build_fluent_bundle("en", source).is_ok());
    assert!(extract_locale_entry_schemas("en", source).is_ok());
}

#[test]
fn number_preserves_signed_zero_and_nested_precision_transitions() {
    const SOURCE: &str = r#"
zero = { NUMBER($n) }
rounded = { NUMBER($n, maximumFractionDigits: 0) }
fixed = { NUMBER($n, minimumFractionDigits: 2, maximumFractionDigits: 2) }
nested-zero = { NUMBER(NUMBER($n, maximumFractionDigits: 0), minimumFractionDigits: 2) }
exact-zero = { NUMBER($n, maximumFractionDigits: 0) ->
    [0] exact
   *[other] other
}
literal-zero = { NUMBER(-0.00) }
significant-to-fraction = { NUMBER(NUMBER($n, minimumSignificantDigits: 3), maximumFractionDigits: 2) }
fraction-to-significant = { NUMBER(NUMBER($n, minimumFractionDigits: 3), maximumSignificantDigits: 2) }
nested-fraction-category = { NUMBER(NUMBER($n, minimumSignificantDigits: 3), maximumFractionDigits: 2) ->
    [one] one
   *[other] other
}
nested-significant-category = { NUMBER(NUMBER($n, minimumFractionDigits: 3), maximumSignificantDigits: 2) ->
    [one] one
   *[other] other
}
nested-padding = { NUMBER(NUMBER($n, minimumIntegerDigits: 4, useGrouping: 0), minimumFractionDigits: 2) }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, n, expected) in [
        ("zero", -0.0, "-0"),
        ("zero", 0.0, "0"),
        ("rounded", -0.4, "-0"),
        ("rounded", -0.5, "-1"),
        ("rounded", 0.4, "0"),
        ("fixed", -0.004, "-0.00"),
        ("nested-zero", -0.4, "-0.00"),
        ("exact-zero", -0.4, "exact"),
        ("literal-zero", 0.0, "-0.00"),
        ("significant-to-fraction", 1.0, "1.00"),
        ("fraction-to-significant", 1.0, "1"),
        ("nested-fraction-category", 1.0, "other"),
        ("nested-significant-category", 1.0, "one"),
        ("nested-padding", 1.0, "0001.00"),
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
}

#[test]
fn number_defaults_preserve_visible_precision_instead_of_rounding_to_three_digits() {
    const SOURCE: &str = r#"
plain = { NUMBER($n) }
floor = { NUMBER($n, minimumFractionDigits: 2) }
literal = { NUMBER(1.2300) }
nested = { NUMBER(NUMBER($n, minimumFractionDigits: 4)) }
category = { NUMBER(1.0000) ->
    [one] one
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, n, expected) in [
        ("plain", 1.23456789, "1.23456789"),
        ("plain", 1e-19, "0.0000000000000000001"),
        ("floor", 1.23456789, "1.23456789"),
        ("literal", 0.0, "1.2300"),
        ("nested", 1.0, "1.0000"),
        ("category", 0.0, "other"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{key}");
        }
    }
}

#[test]
fn external_numeric_metadata_rejects_currency_display_in_decimal_domain() {
    use fluent_bundle::types::{
        FluentNumber, FluentNumberCurrencyDisplayStyle, FluentNumberOptions,
    };
    let number = FluentNumber::new(
        0.125,
        FluentNumberOptions {
            currency_display: FluentNumberCurrencyDisplayStyle::Code,
            ..Default::default()
        },
    );
    assert!(try_fluent_args!(n = number.clone()).is_err());
    let mut args = FluentArgs::new();
    args.set("n", number);
    const SOURCE: &str = r#"
number = { NUMBER($n) }
percent = { PERCENT($n) }
"#;
    let messages = UiMessages::new("en-US", &[("en-US", SOURCE)]);
    for key in ["number", "percent"] {
        assert!(
            messages
                .try_format(Some("en-US"), key, Some(&args))
                .is_err()
        );
        assert_eq!(
            messages.format(Some("en-US"), key, Some(&args), "fallback"),
            "fallback"
        );
    }
}

#[test]
fn rounded_cardinal_categories_agree_across_russian_and_arabic_shared_vectors() {
    const SOURCE: &str = r#"
rounded = { NUMBER($n, maximumFractionDigits: 0) ->
    [zero] zero
    [one] one
    [two] two
    [few] few
    [many] many
   *[other] other
}
scaled = { NUMBER($n, minimumFractionDigits: 2) ->
    [zero] zero
    [one] one
    [two] two
    [few] few
    [many] many
   *[other] other
}
"#;
    const BUNDLES: &[(&str, &str)] = &[("ru", SOURCE), ("ar", SOURCE)];
    let eager = UiMessages::new("ru", BUNDLES);
    let lazy = LazyUiMessages::new("ru", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (locale, key, n, expected) in [
        ("ru", "rounded", 1.49, "one"),
        ("ru", "rounded", 1.5, "few"),
        ("ru", "rounded", 4.5, "many"),
        ("ru", "rounded", -21.4, "one"),
        ("ru", "scaled", 1.0, "other"),
        ("ar", "rounded", 0.49, "zero"),
        ("ar", "rounded", 1.5, "two"),
        ("ar", "rounded", 2.5, "few"),
        ("ar", "rounded", 10.5, "many"),
        ("ar", "scaled", 1.25, "other"),
    ] {
        let args = fluent_args!(n = n);
        for result in [
            eager.try_format(Some(locale), key, Some(&args)),
            lazy.try_format(Some(locale), key, Some(&args)),
            prepared.try_format(Some(locale), key, Some(&args)),
        ] {
            assert_eq!(result.unwrap(), expected, "{locale} {key} {n}");
        }
    }
}
