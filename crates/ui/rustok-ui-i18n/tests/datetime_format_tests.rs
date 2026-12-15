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

fn strip_isolates(value: &str) -> String {
    value.replace(['\u{2068}', '\u{2069}'], "")
}

#[test]
fn date_formatting_uses_locale_calendar_and_hour_cycle() {
    let english = UiDateTimeFormatter::new("en-US", Some(UiDateStyle::Long), None).unwrap();
    assert_eq!(english.format("2025-01-15").unwrap(), "January 15, 2025");
    let german = UiDateTimeFormatter::new("de-DE", Some(UiDateStyle::Long), None).unwrap();
    assert_eq!(german.format("2025-01-15").unwrap(), "15. Januar 2025");

    let buddhist =
        UiDateTimeFormatter::new("en-u-ca-buddhist", Some(UiDateStyle::Long), None).unwrap();
    assert!(buddhist.format("2025-01-15").unwrap().contains("2568"));

    let time = UiDateTimeFormatter::new("en-US-u-hc-h23", None, Some(UiTimeStyle::Short)).unwrap();
    assert_eq!(time.format("2025-01-15T16:09:35").unwrap(), "16:09");
}

#[test]
fn explicit_utc_millis_and_wall_time_agree_without_host_time_zone() {
    let formatter = UiDateTimeFormatter::new(
        "en-GB-u-hc-h23",
        Some(UiDateStyle::Long),
        Some(UiTimeStyle::Medium),
    )
    .unwrap();
    assert_eq!(
        formatter.format_unix_millis(0).unwrap(),
        formatter.format("1970-01-01T00:00:00Z").unwrap(),
    );
    assert_eq!(
        formatter.format_unix_millis(-1000).unwrap(),
        formatter.format("1969-12-31T23:59:59").unwrap(),
    );
}

#[test]
fn invalid_dates_and_missing_fields_have_typed_failures() {
    let date = UiDateTimeFormatter::new("en", Some(UiDateStyle::Medium), None).unwrap();
    for value in [
        "0000-01-01",
        "2025-02-29",
        "2025-01-01T24:00:00",
        "2025-01-01T23:59:60",
        "2025-01-01T01:02:03-00:00",
        "2025-01-01T01:02:03.1234567890Z",
        "0001-01-01T00:00:00+01:00",
        "9999-12-31T23:59:59-01:00",
        "2025-1-1",
        "2025-01-01 ",
        "2025-01-01Z",
        "٢٠٢٥-01-01",
    ] {
        assert_eq!(
            date.format(value),
            Err(DateTimeFormatError::InvalidDateTime),
            "{value}"
        );
    }
    assert!(date.format("2024-02-29").is_ok());
    assert_eq!(
        date.format_unix_millis(i64::MAX),
        Err(DateTimeFormatError::InvalidDateTime)
    );
    let time = UiDateTimeFormatter::new("en", None, Some(UiTimeStyle::Short)).unwrap();
    assert_eq!(
        time.format("2025-01-15"),
        Err(DateTimeFormatError::MissingTime)
    );
    assert!(matches!(
        UiDateTimeFormatter::new("en", None, None),
        Err(DateTimeFormatError::MissingStyle)
    ));
}

#[test]
fn fluent_datetime_agrees_with_explicit_formatter_across_catalog_modes() {
    const SOURCE: &str = r#"
date = { DATETIME($date, dateStyle: "long") }
both = { DATETIME($date, dateStyle: "full", timeStyle: "short") }
time = { DATETIME($date, timeStyle: "medium") }
field = Date
    .label = { DATETIME($date, dateStyle: "short") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog");
    let args = fluent_args!(date = "2025-01-15T16:09:35");
    for locale in ["en", "de"] {
        for (key, date, time) in [
            ("date", Some(UiDateStyle::Long), None),
            ("both", Some(UiDateStyle::Full), Some(UiTimeStyle::Short)),
            ("time", None, Some(UiTimeStyle::Medium)),
        ] {
            let expected = UiDateTimeFormatter::new(locale, date, time)
                .unwrap()
                .format("2025-01-15T16:09:35")
                .unwrap();
            for result in [
                eager.try_format(Some(locale), key, Some(&args)),
                lazy.try_format(Some(locale), key, Some(&args)),
                prepared.try_format(Some(locale), key, Some(&args)),
            ] {
                assert_eq!(strip_isolates(&result.unwrap()), expected);
            }
        }
    }
    let expected = UiDateTimeFormatter::new("de", Some(UiDateStyle::Short), None)
        .unwrap()
        .format("1970-01-01")
        .unwrap();
    let args = fluent_args!(date = 0);
    assert_eq!(
        strip_isolates(
            &prepared
                .try_format_attribute(Some("de"), "field", "label", Some(&args))
                .unwrap()
        ),
        expected,
    );
}

#[test]
fn bad_datetime_calls_are_rejected_and_runtime_failures_do_not_leak() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { DATETIME() }\n",
        "value = { DATETIME($date, dateStyle: \"invalid\") }\n",
        "value = { DATETIME($date, timeStyle: \"long\") }\n",
        "value = { DATETIME($date, timeZone: \"Invalid/Zone\") }\n",
        "value = { DATETIME(\"2025-01-01\", timeZone: \"UTC\") }\n",
        "value = { DATETIME(\"2025-02-29\") }\n",
        "value = { DATETIME(\"2025-01-01\", timeStyle: \"short\") }\n",
        "value = { DATETIME(1.5) }\n",
    ] {
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{source}"
        );
    }
    const SOURCE: &str = "value = { DATETIME($date, timeStyle: \"short\") }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let messages = UiMessages::new("en", BUNDLES);
    for date in ["invalid", "2025-01-01"] {
        let args = fluent_args!(date = date);
        assert!(matches!(
            messages.try_format(Some("en"), "value", Some(&args)),
            Err(I18nError::DateTimeFormattingFailed { .. })
        ));
        assert_eq!(
            messages.format(Some("en"), "value", Some(&args), "fallback"),
            "fallback"
        );
    }
    let args = fluent_args!(date = "2025-01-01T00:00:00");
    assert!(
        messages
            .try_format(Some("en"), "value", Some(&args))
            .is_ok()
    );
}

#[test]
fn iana_conversion_handles_dst_gaps_overlaps_and_explicit_offsets() {
    let formatter =
        UiDateTimeFormatter::new("en-GB-u-hc-h23", None, Some(UiTimeStyle::Medium)).unwrap();
    let zone = "America/New_York";
    for (instant, expected) in [
        ("2025-03-09T06:59:59Z", "01:59:59"),
        ("2025-03-09T07:00:00Z", "03:00:00"),
        ("2025-11-02T05:30:00Z", "01:30:00"),
        ("2025-11-02T06:30:00Z", "01:30:00"),
        ("2025-11-02T01:30:00-04:00", "01:30:00"),
        ("2025-11-02T01:30:00-05:00", "01:30:00"),
        ("2025-07-01T12:34:56.123456789", "12:34:56"),
        ("2025-07-01T16:34:56.123456789Z", "12:34:56"),
    ] {
        assert_eq!(
            formatter.format_in_time_zone(instant, zone).unwrap(),
            expected,
            "{instant}"
        );
    }
    assert_eq!(
        formatter.format_in_time_zone("2025-03-09T02:30:00", zone),
        Err(DateTimeFormatError::NonexistentLocalTime),
    );
    assert_eq!(
        formatter.format_in_time_zone("2025-11-02T01:30:00", zone),
        Err(DateTimeFormatError::AmbiguousLocalTime),
    );
}

#[test]
fn time_zone_conversion_handles_date_rollover_fractional_offsets_and_negative_instants() {
    let date = UiDateTimeFormatter::new("en-US", Some(UiDateStyle::Long), None).unwrap();
    assert_eq!(
        date.format_in_time_zone("2025-01-01T01:00:00Z", "America/Los_Angeles")
            .unwrap(),
        date.format("2024-12-31").unwrap(),
    );
    assert_eq!(
        date.format_in_time_zone("2024-12-31T23:00:00Z", "Asia/Tokyo")
            .unwrap(),
        date.format("2025-01-01").unwrap(),
    );
    let time = UiDateTimeFormatter::new("en-GB-u-hc-h23", None, Some(UiTimeStyle::Medium)).unwrap();
    assert_eq!(
        time.format_in_time_zone("2025-01-01T00:00:00Z", "Asia/Kathmandu")
            .unwrap(),
        "05:45:00"
    );
    assert_eq!(
        time.format_unix_millis_in_time_zone(0, "Asia/Tokyo")
            .unwrap(),
        "09:00:00"
    );
    assert_eq!(
        time.format_unix_millis_in_time_zone(-1000, "America/New_York")
            .unwrap(),
        "18:59:59"
    );
    assert_eq!(
        time.format_unix_millis(0).unwrap(),
        time.format_unix_millis_in_time_zone(0, "UTC").unwrap()
    );
    assert_eq!(
        date.format_in_time_zone("0001-01-01T00:00:00Z", "Etc/GMT+12"),
        Err(DateTimeFormatError::InvalidDateTime)
    );
    assert_eq!(
        date.format_in_time_zone("9999-12-31T23:59:59Z", "Etc/GMT-14"),
        Err(DateTimeFormatError::InvalidDateTime)
    );
}

#[test]
fn iana_zone_names_are_ascii_case_insensitive() {
    let formatter =
        UiDateTimeFormatter::new("en", Some(UiDateStyle::Long), Some(UiTimeStyle::Short)).unwrap();
    for (canonical, spelling) in [
        ("America/New_York", "america/new_york"),
        ("Asia/Kathmandu", "ASIA/KATHMANDU"),
        ("UTC", "utc"),
    ] {
        assert_eq!(
            formatter
                .format_unix_millis_in_time_zone(0, spelling)
                .unwrap(),
            formatter
                .format_unix_millis_in_time_zone(0, canonical)
                .unwrap()
        );
        assert_eq!(
            formatter
                .format_in_time_zone("2025-01-01T00:00:00Z", spelling)
                .unwrap(),
            formatter
                .format_in_time_zone("2025-01-01T00:00:00Z", canonical)
                .unwrap()
        );
    }
    assert_eq!(
        formatter.format_in_time_zone("2025-03-09T02:30:00", "america/new_york"),
        Err(DateTimeFormatError::NonexistentLocalTime)
    );
    assert_eq!(
        formatter.format_in_time_zone("2025-11-02T01:30:00", "america/new_york"),
        Err(DateTimeFormatError::AmbiguousLocalTime)
    );
}

#[test]
fn zoned_input_is_bounded_strict_and_never_infers_a_host_zone() {
    let formatter = UiDateTimeFormatter::new("en", Some(UiDateStyle::Long), None).unwrap();
    for zone in ["", " Europe/Paris", "Unknown/Zone", "../UTC", "UTC\n", "é"] {
        assert_eq!(
            formatter.format_in_time_zone("2025-01-01T00:00:00Z", zone),
            Err(DateTimeFormatError::InvalidTimeZone)
        );
    }
    assert_eq!(
        formatter.format_in_time_zone("2025-01-01T00:00:00Z", &"A".repeat(129)),
        Err(DateTimeFormatError::InvalidTimeZone)
    );
    for value in [
        "2025-01-01 00:00:00Z",
        "2025-02-29T00:00:00Z",
        "2025-01-01T00:00:60Z",
        "2025-01-01T00:00:00+24:00",
        "2025-01-01T00:00:00+01:60",
        "2025-01-01T00:00:00-00:00",
        "2025-01-01T00:00:00+0100",
        "2025-01-01T00:00:00.Z",
        "2025-01-01T00:00:00.1234567890Z",
        "2025-01-01T00:00:00z",
        "2025-01-01T00:00:00Z ",
        "0000-01-01T00:00:00Z",
    ] {
        assert_eq!(
            formatter.format_in_time_zone(value, "UTC"),
            Err(DateTimeFormatError::InvalidDateTime),
            "{value}"
        );
    }
    assert_eq!(
        formatter.format_in_time_zone("2025-01-01", "UTC"),
        Err(DateTimeFormatError::MissingTime)
    );
    assert_eq!(
        formatter.format_unix_millis_in_time_zone(i64::MIN, "UTC"),
        Err(DateTimeFormatError::InvalidDateTime)
    );
    assert_eq!(
        formatter.format_unix_millis_in_time_zone(i64::MAX, "UTC"),
        Err(DateTimeFormatError::InvalidDateTime)
    );
}

#[test]
fn fluent_datetime_zone_is_explicit_across_catalog_modes_and_uses_style_cache() {
    const SOURCE: &str = r#"
new-york = { DATETIME($instant, dateStyle: "long", timeStyle: "short", timeZone: "America/New_York") }
tokyo = { DATETIME($instant, dateStyle: "long", timeStyle: "short", timeZone: "Asia/Tokyo") }
utc = { DATETIME($instant, dateStyle: "long", timeStyle: "short", timeZone: "UTC") }
literal = { DATETIME("2025-03-09T07:00:00Z", timeStyle: "medium", timeZone: "america/new_york") }
field = Event
    .label = { DATETIME($instant, dateStyle: "long", timeStyle: "short", timeZone: "Asia/Tokyo") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog");
    let args = fluent_args!(instant = 0);
    for locale in ["en", "de"] {
        let formatter =
            UiDateTimeFormatter::new(locale, Some(UiDateStyle::Long), Some(UiTimeStyle::Short))
                .unwrap();
        for (key, zone) in [
            ("new-york", "America/New_York"),
            ("tokyo", "Asia/Tokyo"),
            ("utc", "UTC"),
            ("new-york", "America/New_York"),
        ] {
            let expected = formatter.format_unix_millis_in_time_zone(0, zone).unwrap();
            for result in [
                eager.try_format(Some(locale), key, Some(&args)),
                lazy.try_format(Some(locale), key, Some(&args)),
                prepared.try_format(Some(locale), key, Some(&args)),
            ] {
                assert_eq!(strip_isolates(&result.unwrap()), expected);
            }
        }
        let expected = formatter
            .format_unix_millis_in_time_zone(0, "Asia/Tokyo")
            .unwrap();
        assert_eq!(
            strip_isolates(
                &prepared
                    .try_format_attribute(Some(locale), "field", "label", Some(&args))
                    .unwrap()
            ),
            expected
        );
    }
    for instant in ["2025-03-09T02:30:00", "2025-11-02T01:30:00", "2025-01-01"] {
        let args = fluent_args!(instant = instant);
        for result in [
            eager.try_format(Some("en"), "new-york", Some(&args)),
            lazy.try_format(Some("en"), "new-york", Some(&args)),
            prepared.try_format(Some("en"), "new-york", Some(&args)),
        ] {
            assert!(matches!(
                result,
                Err(I18nError::DateTimeFormattingFailed { .. })
            ));
        }
        assert_eq!(
            eager.format(Some("en"), "new-york", Some(&args), "fallback"),
            "fallback"
        );
    }
    assert!(eager.try_format(Some("en"), "literal", None).is_ok());
    assert!(
        eager
            .try_format(Some("en"), "new-york", Some(&args))
            .is_ok()
    );
}

#[test]
fn zoned_datetime_literals_fail_catalog_admission_when_they_are_ambiguous_or_invalid() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { DATETIME(\"2025-03-09T02:30:00\", timeZone: \"America/New_York\") }\n",
        "value = { DATETIME(\"2025-11-02T01:30:00\", timeZone: \"America/New_York\") }\n",
        "value = { DATETIME(\"2025-01-01T00:00:00-00:00\", timeZone: \"UTC\") }\n",
        "value = { DATETIME(\"9999-12-31T23:59:59Z\", timeZone: \"Asia/Tokyo\") }\n",
        "value = { DATETIME($instant, timeZone: \"Bad/Zone\") }\n",
    ] {
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn datetime_integral_decimal_literals_match_runtime_milliseconds() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};

    const SOURCE: &str = r#"
epoch = { DATETIME(0.0, timeZone: "Asia/Tokyo", timeStyle: "medium") }
before = { DATETIME(-1000.000, timeZone: "UTC", timeStyle: "medium") }
runtime = { DATETIME($instant, timeZone: "UTC", timeStyle: "medium") }
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages.prepare().unwrap();
    let formatter = UiDateTimeFormatter::new("en", None, Some(UiTimeStyle::Medium)).unwrap();
    assert_eq!(
        prepared.try_format(Some("en"), "epoch", None).unwrap(),
        formatter
            .format_unix_millis_in_time_zone(0, "Asia/Tokyo")
            .unwrap(),
    );
    let args = fluent_args!(instant = -1000.0);
    assert_eq!(
        prepared.try_format(Some("en"), "before", None).unwrap(),
        prepared
            .try_format(Some("en"), "runtime", Some(&args))
            .unwrap(),
    );

    // A fractional millisecond must not become integral merely because the
    // source literal rounded to an f64 integer during Fluent parsing.
    let source = "value = { DATETIME(1.0000000000000001) }\n";
    assert!(matches!(
        build_fluent_bundle("en", source),
        Err(BundleBuildError::InvalidDateTime { .. })
    ));
    assert!(matches!(
        extract_locale_entry_schemas("en", source),
        Err(BundleBuildError::InvalidDateTime { .. })
    ));
}

#[test]
fn escaped_datetime_literals_and_options_have_runtime_semantics_at_admission() {
    const SOURCE: &str = r#"
value = { DATETIME("2025-01-01T00:00:00\u005a", timeZone: "Asia/\u0054okyo", timeStyle: "\u0073hort") }
"#;
    let messages = UiMessages::new("en", &[("en", SOURCE)]);
    let prepared = messages.prepare().unwrap();
    let expected = UiDateTimeFormatter::new("en", None, Some(UiTimeStyle::Short))
        .unwrap()
        .format_in_time_zone("2025-01-01T00:00:00Z", "Asia/Tokyo")
        .unwrap();
    assert_eq!(
        prepared.try_format(Some("en"), "value", None).unwrap(),
        expected
    );
}

#[test]
fn unzoned_datetime_uses_the_same_strict_instant_parser_as_explicit_utc() {
    let formatter = UiDateTimeFormatter::new(
        "en-GB-u-hc-h23",
        Some(UiDateStyle::Long),
        Some(UiTimeStyle::Medium),
    )
    .unwrap();
    for (value, equivalent) in [
        ("2025-01-01T00:15:00+01:00", "2024-12-31T23:15:00Z"),
        ("2024-12-31T23:15:00-01:00", "2025-01-01T00:15:00Z"),
        ("2025-01-01T00:00:00.123456789Z", "2025-01-01T00:00:00Z"),
        ("2025-01-01T00:00:00.123", "2025-01-01T00:00:00Z"),
    ] {
        assert_eq!(
            formatter.format(value).unwrap(),
            formatter.format(equivalent).unwrap()
        );
        assert_eq!(
            formatter.format(value).unwrap(),
            formatter.format_in_time_zone(value, "UTC").unwrap()
        );
    }

    const SOURCE: &str = r#"
literal = { DATETIME("2025-01-01T00:15:00+01:00", dateStyle: "long", timeStyle: "medium") }
runtime = { DATETIME($instant, dateStyle: "long", timeStyle: "medium") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-GB", SOURCE)];
    let eager = UiMessages::new("en-GB", BUNDLES);
    let lazy = LazyUiMessages::new("en-GB", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let expected =
        UiDateTimeFormatter::new("en-GB", Some(UiDateStyle::Long), Some(UiTimeStyle::Medium))
            .unwrap()
            .format("2024-12-31T23:15:00Z")
            .unwrap();
    let args = fluent_args!(instant = "2025-01-01T00:15:00+01:00");
    for result in [
        eager.try_format(Some("en-GB"), "literal", None),
        lazy.try_format(Some("en-GB"), "literal", None),
        prepared.try_format(Some("en-GB"), "literal", None),
        eager.try_format(Some("en-GB"), "runtime", Some(&args)),
        lazy.try_format(Some("en-GB"), "runtime", Some(&args)),
        prepared.try_format(Some("en-GB"), "runtime", Some(&args)),
    ] {
        assert_eq!(strip_isolates(&result.unwrap()), expected);
    }
}

#[test]
fn raw_datetime_callback_rejects_invalid_numeric_options() {
    use fluent_bundle::types::{FluentNumber, FluentNumberOptions};
    use fluent_bundle::{FluentArgs, FluentValue};
    use rustok_ui_i18n::build_fluent_bundle;

    let bundle = build_fluent_bundle(
        "en",
        "value = { DATETIME($instant, dateStyle: \"long\") }\n",
    )
    .unwrap();
    let message = bundle.get_message("value").unwrap();
    let pattern = message.value().unwrap();
    let mut args = FluentArgs::new();
    let options = FluentNumberOptions {
        minimum_fraction_digits: Some(usize::MAX),
        ..FluentNumberOptions::default()
    };
    args.set(
        "instant",
        FluentValue::Number(FluentNumber::new(0.0, options)),
    );
    let mut errors = Vec::new();
    let _ = bundle.format_pattern(pattern, Some(&args), &mut errors);
    assert!(!errors.is_empty());

    args.set("instant", 0);
    errors.clear();
    let formatted = bundle.format_pattern(pattern, Some(&args), &mut errors);
    assert!(errors.is_empty());
    assert_eq!(strip_isolates(&formatted), "January 1, 1970");
}

#[test]
fn datetime_fallback_uses_source_catalog_locale_and_does_not_mask_errors() {
    const EN: &str = r#"
fallback-only = { DATETIME($instant, dateStyle: "long", timeZone: "Asia/Tokyo") }
shared = English fallback { $instant }
"#;
    const DE: &str = r#"
shared = { DATETIME($instant, dateStyle: "long", timeZone: "Asia/Tokyo") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", EN), ("de", DE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(instant = "2024-12-31T23:00:00Z");
    let expected = UiDateTimeFormatter::new("en", Some(UiDateStyle::Long), None)
        .unwrap()
        .format_in_time_zone("2024-12-31T23:00:00Z", "Asia/Tokyo")
        .unwrap();
    for result in [
        eager.try_format(Some("de"), "fallback-only", Some(&args)),
        lazy.try_format(Some("de"), "fallback-only", Some(&args)),
        prepared.try_format(Some("de"), "fallback-only", Some(&args)),
    ] {
        assert_eq!(strip_isolates(&result.unwrap()), expected);
    }
    let invalid = fluent_args!(instant = "2025-02-30T00:00:00Z");
    for result in [
        eager.try_format(Some("de"), "shared", Some(&invalid)),
        lazy.try_format(Some("de"), "shared", Some(&invalid)),
        prepared.try_format(Some("de"), "shared", Some(&invalid)),
    ] {
        assert!(matches!(
            result,
            Err(I18nError::DateTimeFormattingFailed { locale, key })
                if locale == "de" && key == "shared"
        ));
    }
}

#[test]
fn explicit_calendar_preferences_convert_iso_dates_without_changing_input_calendar() {
    let iso = "2025-01-15";
    let gregorian = UiDateTimeFormatter::new("en-u-ca-gregory", Some(UiDateStyle::Long), None)
        .unwrap()
        .format(iso)
        .unwrap();
    assert_eq!(gregorian, "January 15, 2025");
    for (calendar, year) in [
        ("buddhist", "2568"),
        ("japanese", "7"),
        ("hebrew", "5785"),
        ("persian", "1403"),
        ("islamic-civil", "1446"),
        ("roc", "114"),
        ("indian", "1946"),
    ] {
        let locale = format!("en-u-ca-{calendar}");
        let formatter = UiDateTimeFormatter::new(&locale, Some(UiDateStyle::Long), None).unwrap();
        let text = formatter.format(iso).unwrap();
        assert_ne!(text, gregorian, "{calendar}");
        assert!(text.contains(year), "{calendar}: {text}");
        assert_eq!(
            text,
            formatter.format("2025-01-15T00:00:00Z").unwrap(),
            "{calendar}"
        );
    }

    let time = UiDateTimeFormatter::new("en-u-hc-h23-nu-arab", None, Some(UiTimeStyle::Short))
        .unwrap()
        .format("2025-01-15T16:09:00")
        .unwrap();
    assert!(time.contains("١٦"), "{time}");
    assert!(time.contains("٠٩"), "{time}");
}

#[test]
fn invalid_datetime_preferences_do_not_silently_use_locale_defaults() {
    for locale in ["en-u-ca-unknown", "en-u-hc-h99", "en-u-nu-foo-bar"] {
        assert!(
            matches!(
                UiDateTimeFormatter::new(locale, Some(UiDateStyle::Long), None),
                Err(DateTimeFormatError::InvalidPreference)
            ),
            "{locale}"
        );
    }
    assert!(UiDateTimeFormatter::new("en-u-co-phonebk", Some(UiDateStyle::Long), None).is_ok());
}

#[test]
fn fluent_calendar_preferences_match_direct_formatting_and_isolate_cache() {
    const SOURCE: &str = r#"
gregorian = { DATETIME($instant, dateStyle: "long", calendar: "gregory") }
buddhist = { DATETIME($instant, dateStyle: "long", calendar: "buddhist") }
persian = { DATETIME($instant, dateStyle: "long", calendar: "persian") }
arabic = { DATETIME($instant, timeStyle: "short", hourCycle: "h23", numberingSystem: "arab") }
latin = { DATETIME($instant, timeStyle: "short", hourCycle: "h23", numberingSystem: "latn") }
twelve = { DATETIME($instant, timeStyle: "short", hourCycle: "h12", numberingSystem: "latn") }
default = { DATETIME($instant, dateStyle: "long") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE), ("de", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let instant = "2025-01-15T16:09:00Z";
    let args = fluent_args!(instant = instant);
    for base in ["en", "de"] {
        for (key, extension, date, time) in [
            ("gregorian", "-u-ca-gregory", Some(UiDateStyle::Long), None),
            ("buddhist", "-u-ca-buddhist", Some(UiDateStyle::Long), None),
            ("persian", "-u-ca-persian", Some(UiDateStyle::Long), None),
            (
                "arabic",
                "-u-hc-h23-nu-arab",
                None,
                Some(UiTimeStyle::Short),
            ),
            ("latin", "-u-hc-h23-nu-latn", None, Some(UiTimeStyle::Short)),
            (
                "twelve",
                "-u-hc-h12-nu-latn",
                None,
                Some(UiTimeStyle::Short),
            ),
            ("default", "", Some(UiDateStyle::Long), None),
            ("buddhist", "-u-ca-buddhist", Some(UiDateStyle::Long), None),
        ] {
            let locale = format!("{base}{extension}");
            let expected = UiDateTimeFormatter::new(&locale, date, time)
                .unwrap()
                .format(instant)
                .unwrap();
            for result in [
                eager.try_format(Some(base), key, Some(&args)),
                lazy.try_format(Some(base), key, Some(&args)),
                prepared.try_format(Some(base), key, Some(&args)),
            ] {
                assert_eq!(strip_isolates(&result.unwrap()), expected, "{locale}");
            }
        }
    }
}

#[test]
fn fluent_calendar_preferences_are_validated_during_catalog_admission() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { DATETIME($instant, calendar: \"unknown\") }",
        "value = { DATETIME($instant, calendar: \"gregory-hc-h23\") }",
        "value = { DATETIME($instant, hourCycle: \"h99\") }",
        "value = { DATETIME($instant, numberingSystem: \"\") }",
        "value = { DATETIME($instant, calendar: 123) }",
    ] {
        assert!(
            matches!(
                build_fluent_bundle("en", source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{source}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en", source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn unusual_zone_transitions_preserve_instants_and_reject_ambiguous_wall_times() {
    let date = UiDateTimeFormatter::new("en-GB", Some(UiDateStyle::Long), None).unwrap();
    let time = UiDateTimeFormatter::new("en-GB-u-hc-h23", None, Some(UiTimeStyle::Medium)).unwrap();
    const CASES: &[(&str, &str, &str, &str)] = &[
        (
            "Australia/Lord_Howe",
            "2025-10-04T15:29:59.999999999Z",
            "2025-10-05",
            "01:59:59",
        ),
        (
            "Australia/Lord_Howe",
            "2025-10-04T15:30:00Z",
            "2025-10-05",
            "02:30:00",
        ),
        (
            "Australia/Lord_Howe",
            "2025-04-05T14:59:59Z",
            "2025-04-06",
            "01:59:59",
        ),
        (
            "Australia/Lord_Howe",
            "2025-04-05T15:00:00Z",
            "2025-04-06",
            "01:30:00",
        ),
        (
            "Pacific/Apia",
            "2011-12-30T09:59:59Z",
            "2011-12-29",
            "23:59:59",
        ),
        (
            "Pacific/Apia",
            "2011-12-30T10:00:00Z",
            "2011-12-31",
            "00:00:00",
        ),
    ];
    for &(zone, instant, local_date, local_time) in CASES {
        assert_eq!(
            date.format_in_time_zone(instant, zone).unwrap(),
            date.format(local_date).unwrap(),
            "{zone}: {instant}"
        );
        assert_eq!(
            time.format_in_time_zone(instant, zone).unwrap(),
            local_time,
            "{zone}: {instant}"
        );
    }
    for (zone, wall) in [
        ("Australia/Lord_Howe", "2025-10-05T02:15:00"),
        ("Pacific/Apia", "2011-12-30T12:00:00"),
    ] {
        assert_eq!(
            time.format_in_time_zone(wall, zone),
            Err(DateTimeFormatError::NonexistentLocalTime)
        );
    }
    assert_eq!(
        time.format_in_time_zone("2025-04-06T01:45:00", "Australia/Lord_Howe"),
        Err(DateTimeFormatError::AmbiguousLocalTime)
    );
    assert_eq!(
        time.format_in_time_zone("2025-10-05T02:45:00", "Australia/Lord_Howe")
            .unwrap(),
        "02:45:00"
    );
}

#[test]
fn iso_century_leap_years_and_fractional_rollover_are_strict() {
    let date = UiDateTimeFormatter::new("en-GB", Some(UiDateStyle::Long), None).unwrap();
    assert!(date.format("2000-02-29").is_ok());
    assert_eq!(
        date.format("2024-02-29T23:59:59.999999999Z").unwrap(),
        date.format("2024-02-29").unwrap()
    );
    for invalid in [
        "1900-02-29",
        "2100-02-29",
        "2024-02-29T23:59:60Z",
        "2024-02-29T23:59:59-00:00",
        "0001-01-01T00:00:00+00:01",
        "9999-12-31T23:59:59-00:01",
    ] {
        assert_eq!(
            date.format(invalid),
            Err(DateTimeFormatError::InvalidDateTime),
            "{invalid}"
        );
    }
}

#[test]
fn nested_datetime_retains_temporal_value_and_explicit_options() {
    const SOURCE: &str = r#"
zone = { DATETIME(DATETIME($instant, timeStyle: "medium", timeZone: "Asia/Tokyo", hourCycle: "h23"), timeZone: "UTC") }
inherited = { DATETIME(DATETIME($instant, timeStyle: "short", timeZone: "Asia/Tokyo", hourCycle: "h23")) }
style = { DATETIME(DATETIME($instant), timeStyle: "medium", hourCycle: "h23") }
calendar = { DATETIME(DATETIME($instant, dateStyle: "long", calendar: "buddhist"), calendar: "gregory") }
civil = { DATETIME(DATETIME($civil, dateStyle: "long"), dateStyle: "medium") }
wall-zone = { DATETIME(DATETIME($wall, timeStyle: "medium", timeZone: "Asia/Tokyo", hourCycle: "h23"), timeZone: "UTC") }
missing-time = { DATETIME(DATETIME($civil), timeStyle: "short") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-GB", SOURCE)];
    let eager = UiMessages::new("en-GB", BUNDLES);
    let lazy = LazyUiMessages::new("en-GB", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(
        instant = 0,
        civil = "2025-01-15",
        wall = "1970-01-01T09:00:00",
    );
    let civil = UiDateTimeFormatter::new("en-GB", Some(UiDateStyle::Medium), None)
        .unwrap()
        .format("2025-01-15")
        .unwrap();
    for (key, expected) in [
        ("zone", "00:00:00"),
        ("inherited", "09:00"),
        ("style", "00:00:00"),
        ("calendar", "1 January 1970"),
        ("civil", civil.as_str()),
    ] {
        for result in [
            eager.try_format(Some("en-GB"), key, Some(&args)),
            lazy.try_format(Some("en-GB"), key, Some(&args)),
            prepared.try_format(Some("en-GB"), key, Some(&args)),
        ] {
            assert_eq!(strip_isolates(&result.unwrap()), expected, "{key}");
        }
    }
    for key in ["missing-time", "wall-zone"] {
        for result in [
            eager.try_format(Some("en-GB"), key, Some(&args)),
            lazy.try_format(Some("en-GB"), key, Some(&args)),
            prepared.try_format(Some("en-GB"), key, Some(&args)),
        ] {
            assert!(
                matches!(result, Err(I18nError::DateTimeFormattingFailed { .. })),
                "{key}"
            );
        }
        assert_eq!(
            eager.format(Some("en-GB"), key, Some(&args), "fallback"),
            "fallback"
        );
    }
}

#[test]
fn datetime_display_values_are_not_direct_selectors() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    let source = "value = { DATETIME($instant) ->\n    [one] one\n   *[other] other\n}\n";
    assert!(matches!(
        build_fluent_bundle("en", source),
        Err(BundleBuildError::InvalidDateTime { .. })
    ));
    assert!(matches!(
        extract_locale_entry_schemas("en", source),
        Err(BundleBuildError::InvalidDateTime { .. })
    ));
}

#[test]
fn fluent_datetime_requires_instants_for_zones_and_preserves_dst_offsets() {
    const SOURCE: &str = r#"
local = { DATETIME($date, timeStyle: "medium", hourCycle: "h23") }
new-york = { DATETIME($date, timeStyle: "medium", hourCycle: "h23", timeZone: "America/New_York") }
utc = { DATETIME($date, timeStyle: "medium", hourCycle: "h23", timeZone: "UTC") }
nested-zone = { DATETIME(DATETIME($date, timeStyle: "medium", hourCycle: "h23"), timeZone: "America/New_York") }
tokyo = { DATETIME($date, timeStyle: "medium", hourCycle: "h23", timeZone: "Asia/Tokyo") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-GB", SOURCE)];
    let eager = UiMessages::new("en-GB", BUNDLES);
    let lazy = LazyUiMessages::new("en-GB", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, date, expected) in [
        ("local", "2025-03-09T02:30:00", "02:30:00"),
        ("new-york", "2025-03-09T06:59:59.999999999Z", "01:59:59"),
        ("new-york", "2025-03-09T07:00:00Z", "03:00:00"),
        ("new-york", "2025-11-02T01:30:00-04:00", "01:30:00"),
        ("new-york", "2025-11-02T01:30:00-05:00", "01:30:00"),
        ("utc", "2025-11-02T01:30:00-04:00", "05:30:00"),
        ("utc", "2025-11-02T01:30:00-05:00", "06:30:00"),
        ("nested-zone", "2025-03-09T07:00:00Z", "03:00:00"),
        ("utc", "2000-02-29T23:59:59.999999999Z", "23:59:59"),
        ("utc", "0001-01-01T00:00:00Z", "00:00:00"),
        ("utc", "9999-12-31T23:59:59Z", "23:59:59"),
    ] {
        let args = fluent_args!(date = date);
        for result in [
            eager.try_format(Some("en-GB"), key, Some(&args)),
            lazy.try_format(Some("en-GB"), key, Some(&args)),
            prepared.try_format(Some("en-GB"), key, Some(&args)),
        ] {
            assert_eq!(strip_isolates(&result.unwrap()), expected, "{key}: {date}");
        }
    }
    for (key, date) in [
        ("new-york", "2025-03-09T02:30:00"),
        ("new-york", "2025-11-02T01:30:00"),
        ("new-york", "2025-01-15T12:00:00"),
        ("nested-zone", "2025-01-15T12:00:00"),
        ("utc", "2025-01-15"),
        ("utc", "1900-02-29T00:00:00Z"),
        ("utc", "2024-02-29T23:59:60Z"),
        ("utc", "2025-01-01T00:00:00-00:00"),
        ("utc", "0001-01-01T00:00:00+00:01"),
        ("tokyo", "9999-12-31T23:59:59Z"),
    ] {
        let args = fluent_args!(date = date);
        for result in [
            eager.try_format(Some("en-GB"), key, Some(&args)),
            lazy.try_format(Some("en-GB"), key, Some(&args)),
            prepared.try_format(Some("en-GB"), key, Some(&args)),
        ] {
            assert!(
                matches!(result, Err(I18nError::DateTimeFormattingFailed { .. })),
                "{key}: {date}"
            );
        }
        assert_eq!(
            eager.format(Some("en-GB"), key, Some(&args), "fallback"),
            "fallback"
        );
    }
    // Direct domain-facing formatting continues to resolve unambiguous wall times.
    let direct =
        UiDateTimeFormatter::new("en-GB-u-hc-h23", None, Some(UiTimeStyle::Medium)).unwrap();
    assert_eq!(
        direct
            .format_in_time_zone("2025-01-15T12:00:00", "America/New_York")
            .unwrap(),
        "12:00:00"
    );
    assert_eq!(
        direct.format_in_time_zone("2025-03-09T02:30:00", "America/New_York"),
        Err(DateTimeFormatError::NonexistentLocalTime)
    );
    assert_eq!(
        direct.format_in_time_zone("2025-11-02T01:30:00", "America/New_York"),
        Err(DateTimeFormatError::AmbiguousLocalTime)
    );
}

#[test]
fn fluent_datetime_rejects_even_unambiguous_civil_literals_with_zone() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        "value = { DATETIME(\"2025-01-15T12:00:00\", timeZone: \"UTC\") }\n",
        "value = { DATETIME(\"2025-01-15T12:00:00.123\", timeZone: \"America/New_York\") }\n",
        "value = { DATETIME(\"2025-01-15\", timeZone: \"UTC\") }\n",
    ] {
        assert!(matches!(
            build_fluent_bundle("en", source),
            Err(BundleBuildError::InvalidDateTime { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en", source),
            Err(BundleBuildError::InvalidDateTime { .. })
        ));
    }
}

#[test]
fn datetime_default_style_is_implicit_medium_and_zone_is_utc() {
    const SOURCE: &str = r#"
default = { DATETIME($date) }
medium = { DATETIME($date, dateStyle: "medium") }
zone = { DATETIME($date, timeZone: "UTC") }
nested = { DATETIME(DATETIME($date), timeStyle: "medium", hourCycle: "h23") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-GB", SOURCE)];
    let eager = UiMessages::new("en-GB", BUNDLES);
    let lazy = LazyUiMessages::new("en-GB", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(date = "2025-01-01T00:15:00+01:00");
    for (key, expected) in [
        ("default", "31 Dec 2024"),
        ("medium", "31 Dec 2024"),
        ("zone", "31 Dec 2024"),
        ("nested", "23:15:00"),
    ] {
        for result in [
            eager.try_format(Some("en-GB"), key, Some(&args)),
            lazy.try_format(Some("en-GB"), key, Some(&args)),
            prepared.try_format(Some("en-GB"), key, Some(&args)),
        ] {
            assert_eq!(strip_isolates(&result.unwrap()), expected, "{key}");
        }
    }
}

#[test]
fn explicit_calendars_and_numbering_systems_share_portable_vectors() {
    const SOURCE: &str = r#"
gregory = { DATETIME($date, dateStyle: "long", calendar: "gregory", numberingSystem: "latn") }
buddhist = { DATETIME($date, dateStyle: "long", calendar: "buddhist", numberingSystem: "latn") }
japanese = { DATETIME($date, dateStyle: "long", calendar: "japanese", numberingSystem: "latn") }
islamic = { DATETIME($date, dateStyle: "long", calendar: "islamic-civil", numberingSystem: "latn") }
latin = { DATETIME($date, timeStyle: "short", hourCycle: "h23", numberingSystem: "latn") }
arabic = { DATETIME($date, timeStyle: "short", hourCycle: "h23", numberingSystem: "arab") }
extended = { DATETIME($date, timeStyle: "short", hourCycle: "h23", numberingSystem: "arabext") }
devanagari = { DATETIME($date, timeStyle: "short", hourCycle: "h23", numberingSystem: "deva") }
nested = { DATETIME(DATETIME($date, dateStyle: "long", calendar: "buddhist", numberingSystem: "arab"), calendar: "gregory", numberingSystem: "latn") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let instant = "2025-01-15T16:09:00Z";
    let args = fluent_args!(date = instant);
    for requested in ["en-US", "en-US-u-ca-buddhist-hc-h12-nu-arab"] {
        for (key, calendar, year) in [
            ("gregory", "gregory", "2025"),
            ("buddhist", "buddhist", "2568"),
            ("japanese", "japanese", "7"),
            ("islamic", "islamic-civil", "1446"),
            ("nested", "gregory", "2025"),
        ] {
            let locale = format!("en-US-u-ca-{calendar}-nu-latn");
            let expected = UiDateTimeFormatter::new(&locale, Some(UiDateStyle::Long), None)
                .unwrap()
                .format(instant)
                .unwrap();
            assert!(expected.contains(year), "{key}: {expected}");
            for result in [
                eager.try_format(Some(requested), key, Some(&args)),
                lazy.try_format(Some(requested), key, Some(&args)),
                prepared.try_format(Some(requested), key, Some(&args)),
            ] {
                assert_eq!(
                    strip_isolates(&result.unwrap()),
                    expected,
                    "{requested}: {key}"
                );
            }
        }
        for (key, expected) in [
            ("latin", "16:09"),
            ("arabic", "١٦:٠٩"),
            ("extended", "۱۶:۰۹"),
            ("devanagari", "१६:०९"),
        ] {
            for result in [
                eager.try_format(Some(requested), key, Some(&args)),
                lazy.try_format(Some(requested), key, Some(&args)),
                prepared.try_format(Some(requested), key, Some(&args)),
            ] {
                assert_eq!(
                    strip_isolates(&result.unwrap()),
                    expected,
                    "{requested}: {key}"
                );
            }
        }
    }
}

#[test]
fn explicit_time_components_and_fractional_seconds_share_portable_vectors() {
    const SOURCE: &str = r#"
minutes = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23") }
seconds = { DATETIME($date, hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23") }
one = { DATETIME($date, hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 1, hourCycle: "h23") }
two = { DATETIME($date, hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 2, hourCycle: "h23") }
three = { DATETIME($date, hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 3, hourCycle: "h23") }
nested = { DATETIME(DATETIME($date, hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 1, hourCycle: "h23", timeZone: "Asia/Tokyo"), fractionalSecondDigits: 3, timeZone: "UTC") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-GB", SOURCE)];
    let eager = UiMessages::new("en-GB", BUNDLES);
    let lazy = LazyUiMessages::new("en-GB", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(date = "2025-01-15T09:04:05.987654321Z");
    for (key, expected) in [
        ("minutes", "09:04"),
        ("seconds", "09:04:05"),
        ("one", "09:04:05.9"),
        ("two", "09:04:05.98"),
        ("three", "09:04:05.987"),
        ("nested", "09:04:05.987"),
    ] {
        for result in [
            eager.try_format(Some("en-GB"), key, Some(&args)),
            lazy.try_format(Some("en-GB"), key, Some(&args)),
            prepared.try_format(Some("en-GB"), key, Some(&args)),
        ] {
            assert_eq!(strip_isolates(&result.unwrap()), expected, "{key}");
        }
    }
    let civil = fluent_args!(date = "2025-01-15");
    assert!(matches!(
        eager.try_format(Some("en-GB"), "three", Some(&civil)),
        Err(I18nError::DateTimeFormattingFailed { .. })
    ));
}

#[test]
fn invalid_time_component_options_fail_catalog_admission() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for options in [
        r#"hour: "2-digit", minute: "2-digit", fractionalSecondDigits: 2"#,
        r#"hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 0"#,
        r#"hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 4"#,
        r#"hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: "2""#,
        r#"hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 1.5"#,
        r#"hour: "2-digit", minute: "2-digit", timeStyle: "short""#,
    ] {
        let source = format!("value = {{ DATETIME($date, {options}) }}\n");
        assert!(
            matches!(
                build_fluent_bundle("en-GB", &source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{options}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en-GB", &source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{options}"
        );
    }
}

#[test]
fn explicit_date_components_share_portable_vectors() {
    const SOURCE: &str = r#"
year = { DATETIME($date, year: "numeric", calendar: "gregory") }
month = { DATETIME($date, month: "long", calendar: "gregory") }
short-month = { DATETIME($date, month: "short", calendar: "gregory") }
day = { DATETIME($date, day: "numeric", calendar: "gregory") }
weekday = { DATETIME($date, weekday: "long", calendar: "gregory") }
month-day = { DATETIME($date, month: "long", day: "numeric", calendar: "gregory") }
year-month = { DATETIME($date, year: "numeric", month: "long", calendar: "gregory") }
date = { DATETIME($date, year: "numeric", month: "long", day: "numeric", calendar: "gregory") }
full-date = { DATETIME($date, year: "numeric", month: "long", day: "numeric", weekday: "long", calendar: "gregory") }
era = { DATETIME($date, year: "numeric", era: "short", calendar: "gregory") }
nested = { DATETIME(DATETIME($date, year: "numeric", month: "short", calendar: "gregory"), month: "long") }
rollover = { DATETIME($instant, year: "numeric", month: "long", day: "numeric", calendar: "gregory", timeZone: "Asia/Tokyo") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let args = fluent_args!(date = "2025-01-15", instant = "2025-01-15T23:30:00Z");
    for (key, expected) in [
        ("year", "2025"),
        ("month", "January"),
        ("short-month", "Jan"),
        ("day", "15"),
        ("weekday", "Wednesday"),
        ("month-day", "January 15"),
        ("year-month", "January 2025"),
        ("date", "January 15, 2025"),
        ("full-date", "Wednesday, January 15, 2025"),
        ("era", "2025 AD"),
        ("nested", "January 2025"),
        ("rollover", "January 16, 2025"),
    ] {
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            assert_eq!(strip_isolates(&result.unwrap()), expected, "{key}");
        }
    }
}

#[test]
fn unsupported_date_component_combinations_are_rejected() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for options in [
        r#"year: "invalid""#,
        r#"month: "invalid""#,
        r#"day: "invalid""#,
        r#"weekday: "invalid""#,
        r#"era: "invalid", year: "numeric""#,
        r#"month: "long", dateStyle: "long""#,
        r#"year: "numeric", day: "numeric""#,
        r#"month: "numeric", day: "2-digit""#,
        r#"month: "long", weekday: "short", day: "numeric""#,
        r#"era: "short""#,
    ] {
        let source = format!("value = {{ DATETIME($date, {options}) }}\n");
        assert!(
            matches!(
                build_fluent_bundle("en-US", &source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{options}"
        );
        assert!(
            matches!(
                extract_locale_entry_schemas("en-US", &source),
                Err(BundleBuildError::InvalidDateTime { .. })
            ),
            "{options}"
        );
    }
}

#[test]
fn localized_offset_components_use_the_instant_at_dst_transitions() {
    const SOURCE: &str = r#"
short = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "shortOffset") }
long = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "longOffset") }
india = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "Asia/Kolkata", timeZoneName: "longOffset") }
utc = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZoneName: "shortOffset") }
nested = { DATETIME(DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "shortOffset"), timeZone: "Asia/Kolkata", timeZoneName: "longOffset") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, instant, expected) in [
        ("short", "2025-03-09T06:59:00Z", "01:59 GMT-5"),
        ("short", "2025-03-09T07:00:00Z", "03:00 GMT-4"),
        ("long", "2025-11-02T01:30:00-04:00", "01:30 GMT-04:00"),
        ("long", "2025-11-02T01:30:00-05:00", "01:30 GMT-05:00"),
        ("india", "2025-01-15T04:00:00Z", "09:30 GMT+05:30"),
        ("nested", "2025-01-15T04:00:00Z", "09:30 GMT+05:30"),
        // ICU4X 2.2 uses a numeric localized offset even for zero.
        // Intl uses the locale's zero-offset name ("GMT" in en-US).
        ("utc", "2025-01-15T04:00:00Z", "04:00 GMT+0"),
    ] {
        let args = fluent_args!(date = instant);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            let actual = strip_isolates(&result.unwrap())
                .replace(['\u{a0}', '\u{202f}'], " ")
                .replace('\u{2212}', "-");
            assert_eq!(actual, expected, "{key}: {instant}");
        }
    }
    for date in ["2025-01-15", "2025-01-15T04:00:00"] {
        let args = fluent_args!(date = date);
        assert!(matches!(
            eager.try_format(Some("en-US"), "utc", Some(&args)),
            Err(I18nError::DateTimeFormattingFailed { .. })
        ));
    }
}

#[test]
fn unsupported_or_civil_offset_component_literals_fail_admission() {
    use rustok_ui_i18n::{build_fluent_bundle, extract_locale_entry_schemas};
    for source in [
        r#"value = { DATETIME("2025-01-15T04:00:00", hour: "2-digit", minute: "2-digit", timeZoneName: "shortOffset") }"#,
        r#"value = { DATETIME($date, hour: "2-digit", minute: "2-digit", timeZoneName: "invalid") }"#,
        r#"value = { DATETIME($date, timeStyle: "short", timeZoneName: "longOffset") }"#,
    ] {
        assert!(matches!(
            build_fluent_bundle("en-US", source),
            Err(BundleBuildError::InvalidDateTime { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas("en-US", source),
            Err(BundleBuildError::InvalidDateTime { .. })
        ));
    }
}

#[test]
fn localized_specific_and_generic_zone_names_share_portable_vectors() {
    const SOURCE: &str = r#"
short = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "short") }
long = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "long") }
short-generic = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "shortGeneric") }
long-generic = { DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "longGeneric") }
nested = { DATETIME(DATETIME($date, hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: "America/New_York", timeZoneName: "short"), timeZone: "America/Los_Angeles", timeZoneName: "long") }
"#;
    const BUNDLES: &[(&str, &str)] = &[("en-US", SOURCE)];
    let eager = UiMessages::new("en-US", BUNDLES);
    let lazy = LazyUiMessages::new("en-US", BUNDLES);
    let prepared = eager.prepare().unwrap();
    for (key, instant, expected) in [
        ("short", "2025-01-15T12:00:00Z", "07:00 EST"),
        ("short", "2025-07-15T12:00:00Z", "08:00 EDT"),
        (
            "long",
            "2025-01-15T12:00:00Z",
            "07:00 Eastern Standard Time",
        ),
        (
            "long",
            "2025-07-15T12:00:00Z",
            "08:00 Eastern Daylight Time",
        ),
        ("short-generic", "2025-01-15T12:00:00Z", "07:00 ET"),
        ("long-generic", "2025-07-15T12:00:00Z", "08:00 Eastern Time"),
        ("short", "2025-11-02T01:30:00-04:00", "01:30 EDT"),
        ("short", "2025-11-02T01:30:00-05:00", "01:30 EST"),
        (
            "nested",
            "2025-07-15T12:00:00Z",
            "05:00 Pacific Daylight Time",
        ),
    ] {
        let args = fluent_args!(date = instant);
        for result in [
            eager.try_format(Some("en-US"), key, Some(&args)),
            lazy.try_format(Some("en-US"), key, Some(&args)),
            prepared.try_format(Some("en-US"), key, Some(&args)),
        ] {
            let actual = strip_isolates(&result.unwrap()).replace(['\u{a0}', '\u{202f}'], " ");
            assert_eq!(actual, expected, "{key}: {instant}");
        }
    }
}
