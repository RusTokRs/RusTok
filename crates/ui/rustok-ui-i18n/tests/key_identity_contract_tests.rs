/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::UiMessages;

#[test]
fn dotted_and_kebab_spellings_share_one_message_identity() {
    static MESSAGES: UiMessages =
        UiMessages::new("en", &[("en", "account-profile-title = Profile title\n")]);

    assert_eq!(
        MESSAGES.t(Some("en"), "account.profile.title", "fallback"),
        "Profile title"
    );
    assert_eq!(
        MESSAGES.t(Some("en"), "account-profile-title", "fallback"),
        "Profile title"
    );
}

#[test]
fn aliases_keep_identical_fallback_behavior() {
    static MESSAGES: UiMessages = UiMessages::new(
        "en",
        &[
            ("en", "account-profile-title = English title\n"),
            ("ru", "other = Другое\n"),
        ],
    );

    assert_eq!(
        MESSAGES.t(Some("ru-RU"), "account.profile.title", "fallback"),
        "English title"
    );
    assert_eq!(
        MESSAGES.t(Some("ru-RU"), "account-profile-title", "fallback"),
        "English title"
    );
}

#[test]
fn explicit_attributes_and_dotted_value_aliases_have_independent_fallbacks() {
    use rustok_ui_i18n::{I18nError, LazyUiMessages, fluent_args};

    const EN: &str = "account = Account\n    .title = English attribute\n    .hint = English hint\n    .broken = English safe\naccount-title = English value\n";
    const RU: &str = "account =\n    .title = Russian attribute\n    .broken = { $name }\n";
    const BUNDLES: &[(&str, &str)] = &[("en", EN), ("ru", RU)];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    // Use lenient facades here: the localized broken attribute deliberately
    // violates the strict cross-locale variable contract.
    for value in [
        eager.t(Some("ru-RU"), "account.title", "fallback"),
        lazy.t(Some("ru-RU"), "account.title", "fallback"),
    ] {
        assert_eq!(value, "English value");
    }
    for value in [
        eager.t(Some("ru-RU"), "account", "fallback"),
        lazy.t(Some("ru-RU"), "account", "fallback"),
    ] {
        assert_eq!(value, "Account");
    }
    for value in [
        eager.format_attribute(Some("ru-RU"), "account", "title", None, "fallback"),
        lazy.format_attribute(Some("ru-RU"), "account", "title", None, "fallback"),
    ] {
        assert_eq!(value, "Russian attribute");
    }
    for value in [
        eager.format_attribute(Some("ru-RU"), "account", "hint", None, "fallback"),
        lazy.format_attribute(Some("ru-RU"), "account", "hint", None, "fallback"),
    ] {
        assert_eq!(value, "English hint");
    }
    for result in [
        eager.try_format_attribute(Some("ru-RU"), "account", "broken", None),
        lazy.try_format_attribute(Some("ru-RU"), "account", "broken", None),
    ] {
        assert!(
            matches!(result, Err(I18nError::FormattingFailed { locale, .. }) if locale == "ru")
        );
    }
    for value in [
        eager.format_attribute(Some("ru-RU"), "account", "broken", None, "fallback"),
        lazy.format_attribute(Some("ru-RU"), "account", "broken", None, "fallback"),
    ] {
        assert_eq!(value, "fallback");
    }
    let args = fluent_args!(name = "Ada");
    assert!(
        eager
            .try_format_attribute(Some("ru-RU"), "account", "broken", Some(&args))
            .is_ok()
    );
    assert!(
        lazy.try_format_attribute(Some("ru-RU"), "account", "broken", Some(&args))
            .is_ok()
    );
}
