/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK UI i18n
//!
//! Framework-agnostic Project Fluent message catalogs, locale normalization,
//! Accept-Language parsing, and UI message translation helpers for RusToK.

mod accept_language;
mod arguments;
pub mod bundle;
mod datetime;
mod decimal;
mod dimension;
pub mod error;
mod formatting;
mod lazy;
mod list;
pub mod locale;
#[macro_use]
pub mod macros;
pub mod messages;
pub mod prelude;

// `BundleBuildError` and `I18nError` name `FluentError` and
// `LanguageIdentifierError` in public variants, so consumers must be able to
// spell those types without taking their own `fluent-bundle`/`unic-langid`
// dependency and keeping the versions aligned by hand.
pub use fluent_bundle::resolver::{MAX_FORMATTED_BYTES, MAX_RESOLUTION_STEPS};
pub use fluent_bundle::{FluentArgs, FluentError, FluentValue};
#[deprecated(
    since = "0.1.0",
    note = "Pass standard BCP-47 locale strings or use `unic_langid` directly if low-level parsing is needed."
)]
pub use unic_langid::LanguageIdentifier;
pub use unic_langid::LanguageIdentifierError;

pub use accept_language::{
    AcceptLanguageError, AcceptLanguagePreference, MAX_ACCEPT_LANGUAGE_LEN,
    MAX_ACCEPT_LANGUAGE_RANGES, accept_language_catalog_locales, accept_language_locales,
    parse_accept_language, preferred_catalog_locale_from_accept_language,
    preferred_locale_from_accept_language, try_parse_accept_language,
};
pub use arguments::{FluentArgumentError, TryFluentValue};
pub use bundle::{
    FluentCatalog, FluentCatalogBuildReport, MAX_CATALOG_DECLARATIONS, MAX_FTL_CATALOG_BYTES,
    MAX_FTL_RESOURCE_BYTES, build_fluent_bundle, build_fluent_catalog, build_fluent_catalog_report,
    try_build_fluent_catalog,
};
pub use datetime::{DateTimeFormatError, UiDateStyle, UiDateTimeFormatter, UiTimeStyle};
pub use decimal::{DecimalFormatError, MAX_DECIMAL_INPUT_LEN, UiDecimalFormatter};
pub use dimension::{UiCurrencyDisplay, UiCurrencyFormatter, UiPercentFormatter};
pub use error::{BundleBuildError, I18nError, MessageKeyError};
pub use lazy::{LazyUiLocaleTranslator, LazyUiMessages};
#[allow(deprecated)]
#[deprecated(
    since = "0.1.0",
    note = "Use `locale_candidates` instead. This internal helper will be made private before 1.0."
)]
pub use locale::push_locale_candidate;
#[allow(deprecated)]
#[deprecated(
    since = "0.1.0",
    note = "Internal helper; will be made private before 1.0."
)]
pub use locale::push_unique;
pub use locale::{
    MAX_LOCALE_TAG_LEN, TextDirection, locale_candidates, locale_fallback_chain,
    locale_text_direction, normalize_admin_locale, normalize_locale_tag, normalize_unicode_locale,
};
pub use messages::{
    MAX_MESSAGE_KEY_LEN, MAX_SCHEMA_EXPANSION_UNITS, MessageEntrySchema, MessageSchema,
    PreparedUiMessages, ResolvedMessage, SchemaVariablePolicy, UiLocaleTranslator, UiMessages,
    UiTranslator, extract_locale_entry_schemas, extract_locale_schemas, resolve_fluent_attribute,
    resolve_fluent_attribute_with_locale, resolve_fluent_message,
    resolve_fluent_message_with_locale, try_resolve_fluent_attribute,
    try_resolve_fluent_attribute_with_locale, try_resolve_fluent_message,
    try_resolve_fluent_message_with_locale, validate_catalog_schemas,
    validate_catalog_schemas_with_policy, validate_message_attribute, validate_message_key,
    with_kebab_key,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn without_bidi_isolates(value: &str) -> String {
        value.replace(['\u{2068}', '\u{2069}'], "")
    }

    #[test]
    fn normalize_locale_tag_supports_iso_639_three_letter_codes() {
        assert_eq!(normalize_locale_tag("fil"), Some("fil".to_string()));
        assert_eq!(normalize_locale_tag("yue"), Some("yue".to_string()));
        assert_eq!(normalize_locale_tag("ru_RU"), Some("ru-RU".to_string()));
        assert_eq!(normalize_locale_tag("pt_BR"), Some("pt-BR".to_string()));
    }

    #[test]
    fn with_kebab_key_converts_without_heap_allocations() {
        with_kebab_key("workflow.table.name", |k| {
            assert_eq!(k, "workflow-table-name");
        });
        with_kebab_key("already-kebab", |k| {
            assert_eq!(k, "already-kebab");
        });
        // Long key beyond stack buffer
        let long_key = "a.".repeat(100);
        with_kebab_key(&long_key, |k| {
            assert!(!k.contains('.'));
            assert!(k.contains('-'));
        });
    }

    #[test]
    fn fluent_russian_plurals_evaluate_correctly() {
        let ftl_ru = r#"
cart-items = { $count ->
    [one] { $count } товар
    [few] { $count } товара
   *[other] { $count } товаров
}
"#;
        let catalog = build_fluent_catalog(&[("ru", ftl_ru)]);
        let translator = UiTranslator::new(&catalog, "ru");

        let mut args1 = FluentArgs::new();
        args1.set("count", 1);
        assert_eq!(
            without_bidi_isolates(&translator.format_message(
                Some("ru"),
                "cart-items",
                Some(&args1),
                "fallback",
            )),
            "1 товар"
        );

        let mut args2 = FluentArgs::new();
        args2.set("count", 3);
        assert_eq!(
            without_bidi_isolates(&translator.format_message(
                Some("ru"),
                "cart-items",
                Some(&args2),
                "fallback",
            )),
            "3 товара"
        );

        let mut args5 = FluentArgs::new();
        args5.set("count", 5);
        assert_eq!(
            without_bidi_isolates(&translator.format_message(
                Some("ru"),
                "cart-items",
                Some(&args5),
                "fallback",
            )),
            "5 товаров"
        );

        let mut args21 = FluentArgs::new();
        args21.set("count", 21);
        assert_eq!(
            without_bidi_isolates(&translator.format_message(
                Some("ru"),
                "cart-items",
                Some(&args21),
                "fallback",
            )),
            "21 товар"
        );
    }

    #[test]
    fn ui_messages_resolves_fluent_bundles_with_macro_args() {
        const FTL_EN: &str = r#"
welcome = Welcome, { $name }!
items-count = { $count ->
    [one] { $count } item
   *[other] { $count } items
}
"#;
        const FTL_RU: &str = r#"
welcome = Добро пожаловать, { $name }!
items-count = { $count ->
    [one] { $count } товар
    [few] { $count } товара
   *[other] { $count } товаров
}
"#;
        static MESSAGES: UiMessages = UiMessages::new("en", &[("en", FTL_EN), ("ru", FTL_RU)]);

        let args = fluent_args!["name" => "Alice"];
        assert_eq!(
            without_bidi_isolates(
                &MESSAGES.format(Some("en"), "welcome", Some(&args), "Fallback",)
            ),
            "Welcome, Alice!"
        );
        assert_eq!(
            without_bidi_isolates(
                &MESSAGES.format(Some("ru"), "welcome", Some(&args), "Fallback",)
            ),
            "Добро пожаловать, Alice!"
        );

        // Test fluent_args! with identifier syntax
        let args_ident = fluent_args!(name = "Bob");
        assert_eq!(
            without_bidi_isolates(&MESSAGES.format(
                Some("en"),
                "welcome",
                Some(&args_ident),
                "Fallback",
            )),
            "Welcome, Bob!"
        );

        let count_args = fluent_args!(count = 3);
        assert_eq!(
            without_bidi_isolates(&MESSAGES.format(
                Some("ru"),
                "items-count",
                Some(&count_args),
                "Fallback",
            )),
            "3 товара"
        );

        // Verify dotted key resolves via kebab-case mapping
        assert_eq!(
            without_bidi_isolates(&MESSAGES.format(
                Some("ru"),
                "items.count",
                Some(&count_args),
                "Fallback",
            )),
            "3 товара"
        );

        // Verify t! macro with arguments
        assert_eq!(
            without_bidi_isolates(&t!(
                MESSAGES,
                Some("ru"),
                "items.count",
                "fallback",
                count = 5
            )),
            "5 товаров"
        );
        assert_eq!(
            without_bidi_isolates(&t!(
                MESSAGES,
                Some("en"),
                "welcome",
                "fallback",
                name = "Charlie"
            )),
            "Welcome, Charlie!"
        );
    }

    #[test]
    fn normalize_admin_locale_maps_correctly() {
        assert_eq!(normalize_admin_locale(Some("ru")), "ru");
        assert_eq!(normalize_admin_locale(Some("ru-RU")), "ru");
        assert_eq!(normalize_admin_locale(Some("ru_RU")), "ru");
        assert_eq!(normalize_admin_locale(Some("en")), "en");
        assert_eq!(normalize_admin_locale(Some("en-US")), "en");
        assert_eq!(normalize_admin_locale(None), "en");
    }

    #[test]
    fn workspace_module_ftl_files_parse_cleanly() {
        use std::fs;
        use std::path::{Path, PathBuf};

        // Reading the workspace is acceptable in a test but not in the crate's
        // runtime contract. A missing directory means the crate was vendored
        // or published outside the monorepo, which is not a failure; an
        // unreadable directory is.
        fn visit_dirs(dir: &Path, ftl_files: &mut Vec<PathBuf>) {
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(error) => panic!("failed to read {dir:?}: {error}"),
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => panic!("failed to read an entry of {dir:?}: {error}"),
                };
                let path = entry.path();
                if path.is_dir() {
                    visit_dirs(&path, ftl_files);
                } else if path.extension().and_then(|value| value.to_str()) == Some("ftl") {
                    ftl_files.push(path);
                }
            }
        }

        let modules_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../modules");
        if !modules_dir.is_dir() {
            return;
        }

        let mut ftl_files = Vec::new();
        visit_dirs(&modules_dir, &mut ftl_files);

        assert!(!ftl_files.is_empty(), "Expected to find module .ftl files");

        for file_path in ftl_files {
            let content = fs::read_to_string(&file_path)
                .unwrap_or_else(|e| panic!("Failed to read {file_path:?}: {e}"));
            // The catalog's locale is its file stem. Deriving it from a `ru`
            // prefix silently built every other catalog — `ar.ftl` included —
            // as English, so locale-specific plural categories were never
            // exercised.
            let Some(locale) = file_path.file_stem().and_then(|v| v.to_str()) else {
                panic!("catalog file name is not valid UTF-8: {file_path:?}");
            };
            build_fluent_bundle(locale, &content).unwrap_or_else(|e| {
                panic!("Failed to parse Fluent resource in {file_path:?}: {e}")
            });
        }
    }

    #[test]
    fn test_multiline_json_placeholder() {
        let ftl = r#"
page-builder-translations-valuesPlaceholder =
    {"{"}
      "en": "Welcome",
      "ru": "Добро пожаловать"
    {"}"}

page-builder-translations-localizedMetadataValuesPlaceholder =
    {"{"}
      "title": {"{"} "en": "Home", "ru": "Главная" {"}"},
      "description": {"{"} "en": "Welcome", "ru": "Добро пожаловать" {"}"}
    {"}"}
"#;
        let bundle = build_fluent_bundle("en", ftl).unwrap();
        assert!(bundle.has_message("page-builder-translations-valuesPlaceholder"));
        assert!(bundle.has_message("page-builder-translations-localizedMetadataValuesPlaceholder"));
    }

    mod mock_module {
        const EN_FTL: &str =
            "test-title = Title\n    .aria-label = English title\ntest-greet = Hello, { $name }!\n";
        const RU_FTL: &str = "test-title = Заголовок\n    .aria-label = Русский заголовок\ntest-greet = Привет, { $name }!\n";

        super::declare_module_i18n!("en", &[("en", EN_FTL), ("ru", RU_FTL)]);

        #[test]
        fn declare_module_i18n_expands_and_resolves_correctly() {
            assert_eq!(t(Some("en"), "test.title", "Fallback"), "Title");
            assert_eq!(t(Some("ru"), "test.title", "Fallback"), "Заголовок");
            assert_eq!(t(Some("fr"), "test.title", "Fallback"), "Title");
            assert_eq!(t(Some("en"), "missing.key", "Fallback"), "Fallback");
            assert_eq!(
                format_attribute(Some("ru"), "test.title", "aria-label", None, "Fallback",),
                "Русский заголовок"
            );
            assert!(validate().is_ok());
            assert!(initialization_diagnostics().is_empty());

            let args = fluent_args!(name = "Иван");
            assert_eq!(
                super::without_bidi_isolates(&format(
                    Some("ru"),
                    "test.greet",
                    Some(&args),
                    "Fallback",
                )),
                "Привет, Иван!"
            );
            assert_eq!(
                super::without_bidi_isolates(&crate::t!(
                    MESSAGES,
                    Some("ru"),
                    "test.greet",
                    "Fallback",
                    name = "Иван"
                )),
                "Привет, Иван!"
            );
        }
    }
}

#[cfg(test)]
mod contract_tests;
