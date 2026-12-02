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

    let buddhist = UiDateTimeFormatter::new("en-u-ca-buddhist", Some(UiDateStyle::Long), None).unwrap();
    assert!(buddhist.format("2025-01-15").unwrap().contains("2568"));

    let time = UiDateTimeFormatter::new("en-US-u-hc-h23", None, Some(UiTimeStyle::Short)).unwrap();
    assert_eq!(time.format("2025-01-15T16:09:35").unwrap(), "16:09");
}

#[test]
fn explicit_utc_millis_and_wall_time_agree_without_host_time_zone() {
    let formatter = UiDateTimeFormatter::new(
        "en-GB-u-hc-h23", Some(UiDateStyle::Long), Some(UiTimeStyle::Medium),
    ).unwrap();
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
    for value in ["0000-01-01", "2025-02-29", "2025-01-01T24:00:00", "2025-01-01T23:59:60",
        "2025-01-01T01:02:03+01:00", "2025-01-01T01:02:03.123Z", "2025-1-1",
        "2025-01-01 ", "2025-01-01Z", "٢٠٢٥-01-01"] {
        assert_eq!(date.format(value), Err(DateTimeFormatError::InvalidDateTime), "{value}");
    }
    assert!(date.format("2024-02-29").is_ok());
    assert_eq!(date.format_unix_millis(i64::MAX), Err(DateTimeFormatError::InvalidDateTime));
    let time = UiDateTimeFormatter::new("en", None, Some(UiTimeStyle::Short)).unwrap();
    assert_eq!(time.format("2025-01-15"), Err(DateTimeFormatError::MissingTime));
    assert!(matches!(UiDateTimeFormatter::new("en", None, None), Err(DateTimeFormatError::MissingStyle)));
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
            let expected = UiDateTimeFormatter::new(locale, date, time).unwrap()
                .format("2025-01-15T16:09:35").unwrap();
            for result in [
                eager.try_format(Some(locale), key, Some(&args)),
                lazy.try_format(Some(locale), key, Some(&args)),
                prepared.try_format(Some(locale), key, Some(&args)),
            ] {
                assert_eq!(strip_isolates(&result.unwrap()), expected);
            }
        }
    }
    let expected = UiDateTimeFormatter::new("de", Some(UiDateStyle::Short), None).unwrap()
        .format("1970-01-01").unwrap();
    let args = fluent_args!(date = 0);
    assert_eq!(
        strip_isolates(&prepared.try_format_attribute(Some("de"), "field", "label", Some(&args)).unwrap()),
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
        "value = { DATETIME($date, timeZone: \"UTC\") }\n",
        "value = { DATETIME(\"2025-02-29\") }\n",
        "value = { DATETIME(\"2025-01-01\", timeStyle: \"short\") }\n",
        "value = { DATETIME(1.5) }\n",
    ] {
        assert!(matches!(build_fluent_bundle("en", source), Err(BundleBuildError::InvalidDateTime { .. })), "{source}");
        assert!(matches!(extract_locale_entry_schemas("en", source), Err(BundleBuildError::InvalidDateTime { .. })), "{source}");
    }
    const SOURCE: &str = "value = { DATETIME($date, timeStyle: \"short\") }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let messages = UiMessages::new("en", BUNDLES);
    for date in ["invalid", "2025-01-01"] {
        let args = fluent_args!(date = date);
        assert!(matches!(messages.try_format(Some("en"), "value", Some(&args)), Err(I18nError::DateTimeFormattingFailed { .. })));
        assert_eq!(messages.format(Some("en"), "value", Some(&args), "fallback"), "fallback");
    }
    let args = fluent_args!(date = "2025-01-01T00:00:00");
    assert!(messages.try_format(Some("en"), "value", Some(&args)).is_ok());
}
