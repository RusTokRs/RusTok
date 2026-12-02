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

const EN_FTL: &str = "hello = Hello\nwelcome = Welcome, { $name }!\n";
static MESSAGES: UiMessages = UiMessages::new("en", &[("en", EN_FTL)]);

#[test]
fn prelude_exposes_the_supported_high_level_consumer_surface() {
    assert_eq!(t!(MESSAGES, Some("en"), "hello", "fallback"), "Hello");

    let _args: FluentArgs<'_> = fluent_args!(name = "Ada");

    let prepared: PreparedUiMessages = MESSAGES
        .prepare()
        .expect("the public API contract fixture must build strictly");
    assert_eq!(prepared.t(Some("en"), "hello", "fallback"), "Hello");

    let translator: UiTranslator<'_> = prepared.translator();
    assert_eq!(translator.t(Some("en"), "hello", "fallback"), "Hello");

    let locale_translator: UiLocaleTranslator<'_> = prepared.for_locale(Some("en"));
    assert_eq!(locale_translator.t("hello", "fallback"), "Hello");

    assert_eq!(
        locale_text_direction("ar"),
        Some(TextDirection::RightToLeft)
    );

    const LAZY_BUNDLES: &[(&str, &str)] = &[("en", EN_FTL)];
    let lazy: LazyUiMessages = LazyUiMessages::new("en", LAZY_BUNDLES);
    let lazy_translator: LazyUiLocaleTranslator<'_> = lazy.for_locale(Some("en"));
    assert_eq!(lazy_translator.t("hello", "fallback"), "Hello");
}

#[test]
#[allow(deprecated)]
fn deprecated_compatibility_symbols_remain_callable_before_1_0() {
    use rustok_ui_i18n::{LanguageIdentifier, push_locale_candidate, push_unique};

    let mut candidates = Vec::new();
    push_locale_candidate(&mut candidates, Some("en-US"));
    assert_eq!(candidates, vec!["en-US", "en"]);

    push_unique(&mut candidates, "fr");
    assert_eq!(candidates, vec!["en-US", "en", "fr"]);

    let parsed: Result<LanguageIdentifier, _> = "en-US".parse();
    assert!(parsed.is_ok());
}

#[test]
fn translation_macro_supports_unbound_and_locale_bound_facades_with_arguments() {
    let prepared = MESSAGES.prepare().expect("fixture must validate");
    let translator = prepared.translator();
    let bound = translator.for_locale(Some("en"));
    let lazy = LazyUiMessages::new("en", &[("en", EN_FTL)]);
    let lazy_bound = lazy.for_locale(Some("en"));

    assert_eq!(t!(translator, Some("en"), "hello", "fallback"), "Hello");
    assert_eq!(t!(bound, "hello", "fallback"), "Hello");
    assert_eq!(t!(lazy_bound, "hello", "fallback"), "Hello");

    let expected = MESSAGES.format(
        Some("en"), "welcome", Some(&fluent_args!(name = "Ada")), "fallback",
    );
    assert_eq!(t!(translator, Some("en"), "welcome", "fallback", name = "Ada"), expected);
    assert_eq!(t!(bound, "welcome", "fallback", name = "Ada"), expected);
    assert_eq!(t!(lazy_bound, "welcome", "fallback", "name" => "Ada"), expected);
}

#[test]
fn checked_arguments_preserve_source_integer_precision_and_fail_atomically() {
    use std::borrow::Cow;

    let number = 9_007_199_254_740_992_u64;
    let args = try_fluent_args!(
        count = &number,
        name = String::from("Ada"),
        optional = Some(Cow::Borrowed("text")),
    ).unwrap();
    assert!(matches!(args.get("count"), Some(FluentValue::Number(n)) if n.value == 9_007_199_254_740_992.0));
    assert_eq!(args.get("name"), Some(&FluentValue::from("Ada")));
    assert!(matches!(
        try_fluent_args!("missing" => None::<u64>).unwrap().get("missing"),
        Some(FluentValue::None)
    ));
    assert!(try_fluent_args!().unwrap().iter().next().is_none());
    for result in [
        try_fluent_args!(count = 9_007_199_254_740_993_u64),
        try_fluent_args!(count = -9_007_199_254_740_993_i64),
        try_fluent_args!("count" => u128::MAX),
        try_fluent_args!(count = Some(u64::MAX)),
        try_fluent_args!(count = f64::NAN),
    ] {
        assert!(matches!(result, Err(FluentArgumentError::InvalidNumber)));
    }
    assert!(matches!(
        try_fluent_args!(count = FluentValue::Error),
        Err(FluentArgumentError::InvalidValue)
    ));
    let mut calls = 0;
    let result = try_fluent_args!(
        a = { calls += 1; 1_u64 },
        b = { calls += 1; u64::MAX },
        c = { calls += 1; 3_u64 },
    );
    assert!(result.is_err());
    assert_eq!(calls, 2);
}

#[test]
fn raw_error_sentinel_cannot_silently_choose_a_default_variant() {
    const SOURCE: &str = "value = { $count ->\n    [one] one\n   *[other] other\n}\n";
    const BUNDLES: &[(&str, &str)] = &[("en", SOURCE)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().unwrap();
    let mut args = FluentArgs::new();
    args.set("count", FluentValue::Error);
    for result in [
        eager.try_format(Some("en"), "value", Some(&args)),
        lazy.try_format(Some("en"), "value", Some(&args)),
        prepared.try_format(Some("en"), "value", Some(&args)),
    ] {
        assert!(matches!(result, Err(I18nError::InvalidArgument { .. })));
    }
    assert_eq!(eager.format(Some("en"), "value", Some(&args), "fallback"), "fallback");
}

#[test]
fn checked_integers_reject_shortest_roundtrip_that_hides_binary_rounding() {
    assert!(matches!(
        try_fluent_args!(count = 1_000_000_000_000_000_100_u64),
        Err(FluentArgumentError::InvalidNumber)
    ));
    assert!(matches!(
        try_fluent_args!(count = -1_000_000_000_000_000_100_i64),
        Err(FluentArgumentError::InvalidNumber)
    ));
    assert!(try_fluent_args!(count = 1_000_000_000_000_000_000_u64).is_ok());
}
