/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::{
    BundleBuildError, build_fluent_bundle, locale_candidates, normalize_locale_tag,
    normalize_unicode_locale,
};

const UNICODE_EXTENSION: &str = "en-US-u-ca-gregory";
const TRANSFORM_EXTENSION: &str = "de-t-en-us-h0-hybrid";
const PRIVATE_USE_EXTENSION: &str = "de-DE-x-rustok";

#[test]
fn complete_locale_normalization_preserves_well_formed_extensions() {
    assert_eq!(
        normalize_unicode_locale(UNICODE_EXTENSION),
        Some(UNICODE_EXTENSION.to_string())
    );
    assert_eq!(
        normalize_unicode_locale(TRANSFORM_EXTENSION),
        Some(TRANSFORM_EXTENSION.to_string())
    );
    assert_eq!(
        normalize_unicode_locale(PRIVATE_USE_EXTENSION),
        Some(PRIVATE_USE_EXTENSION.to_string())
    );
}

#[test]
fn request_extensions_are_projected_to_catalog_identity_after_validation() {
    assert_eq!(
        normalize_locale_tag(UNICODE_EXTENSION),
        Some("en-US".to_string())
    );
    assert_eq!(
        normalize_locale_tag(TRANSFORM_EXTENSION),
        Some("de".to_string())
    );
    assert_eq!(
        normalize_locale_tag(PRIVATE_USE_EXTENSION),
        Some("de-DE".to_string())
    );
    assert_eq!(
        locale_candidates(Some(UNICODE_EXTENSION), "fr-CA"),
        vec![
            "en-US",
            "en-Latn-US",
            "en-Latn",
            "en",
            "fr-CA",
            "fr-Latn-CA",
            "fr-Latn",
            "fr"
        ]
    );
}

#[test]
fn extension_bearing_catalog_locale_remains_a_typed_error() {
    let error = match build_fluent_bundle(UNICODE_EXTENSION, "hello = Hello") {
        Err(error) => error,
        Ok(_) => panic!("formatting preferences must not become catalog identity"),
    };

    assert!(matches!(error, BundleBuildError::InvalidLocale { .. }));
}

#[test]
fn invalid_extension_bearing_default_is_not_used_as_a_catalog_candidate() {
    use rustok_ui_i18n::{LazyUiMessages, UiMessages};

    const DEFAULT: &str = "fr-CA-u-ca-gregory";
    const BUNDLES: &[(&str, &str)] =
        &[("en", "title = English\n"), ("fr-CA", "title = Français\n")];
    let eager = UiMessages::new(DEFAULT, BUNDLES);
    let lazy = LazyUiMessages::new(DEFAULT, BUNDLES);

    assert_eq!(locale_candidates(None, DEFAULT), vec!["en"]);
    assert_eq!(eager.t(None, "title", "fallback"), "English");
    assert_eq!(lazy.t(None, "title", "fallback"), "English");
    assert_eq!(eager.for_locale(None).t("title", "fallback"), "English");
    assert_eq!(lazy.for_locale(None).t("title", "fallback"), "English");

    // A valid request with the same extension is still projected to fr-CA.
    assert_eq!(eager.t(Some(DEFAULT), "title", "fallback"), "Français");
    assert_eq!(lazy.t(Some(DEFAULT), "title", "fallback"), "Français");
    assert!(matches!(
        eager.prepare(),
        Err(BundleBuildError::InvalidDefaultLocale { .. })
    ));
    assert!(matches!(
        lazy.validate(),
        Err(BundleBuildError::InvalidDefaultLocale { .. })
    ));
}

#[test]
fn duplicate_base_variants_are_rejected_at_every_locale_boundary() {
    use rustok_ui_i18n::{
        accept_language_catalog_locales, accept_language_locales, build_fluent_catalog_report,
        extract_locale_entry_schemas, locale_fallback_chain, locale_text_direction,
        try_build_fluent_catalog,
    };

    const SOURCE: &str = "title = Valid\n";
    for invalid in [
        "sl-rozaj-rozaj",
        "sl-rozaj-biske-ROZAJ",
        "de_DE_1901_1901",
        "sl-rozaj-ROZAJ-u-ca-gregory",
    ] {
        assert_eq!(normalize_unicode_locale(invalid), None, "{invalid}");
        assert_eq!(normalize_locale_tag(invalid), None, "{invalid}");
        assert_eq!(locale_text_direction(invalid), None, "{invalid}");
        assert!(locale_fallback_chain(invalid).is_empty(), "{invalid}");
        assert_eq!(locale_candidates(Some(invalid), "fr"), vec!["fr", "en"]);
        assert_eq!(locale_candidates(None, invalid), vec!["en"]);
        assert!(matches!(
            build_fluent_bundle(invalid, SOURCE),
            Err(BundleBuildError::InvalidLocale { .. })
        ));
        assert!(matches!(
            extract_locale_entry_schemas(invalid, SOURCE),
            Err(BundleBuildError::InvalidLocale { .. })
        ));
        assert!(matches!(
            try_build_fluent_catalog(&[(invalid, SOURCE)]),
            Err(BundleBuildError::InvalidLocale { .. })
        ));
        let report = build_fluent_catalog_report(&[(invalid, SOURCE), ("en", SOURCE)]);
        assert_eq!(report.catalog().len(), 1);
        assert!(report.catalog().contains_key("en"));
        assert!(matches!(
            report.diagnostics(),
            [BundleBuildError::InvalidLocale { .. }]
        ));
        let header = format!("{invalid}, en;q=0.5");
        assert_eq!(accept_language_locales(&header), vec!["en"]);
        assert_eq!(accept_language_catalog_locales(&header), vec!["en"]);
    }
}

#[test]
fn malformed_variant_declaration_does_not_shadow_a_valid_catalog_or_default() {
    use rustok_ui_i18n::{LazyUiMessages, UiMessages};

    const INVALID: &str = "sl-rozaj-ROZAJ";
    const VALID: &str = "sl-rozaj";
    const BUNDLES: &[(&str, &str)] = &[
        (INVALID, "title = Invalid declaration\n"),
        (VALID, "title = Slovenian\n"),
        ("en", "title = English\n"),
    ];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    assert_eq!(eager.t(Some(VALID), "title", "fallback"), "Slovenian");
    assert_eq!(lazy.t(Some(VALID), "title", "fallback"), "Slovenian");
    assert_eq!(
        lazy.declared_locales().collect::<Vec<_>>(),
        vec!["en", VALID]
    );
    assert!(matches!(
        eager.initialization_diagnostics(),
        [BundleBuildError::InvalidLocale { .. }]
    ));
    assert!(matches!(
        lazy.declaration_diagnostics(),
        [BundleBuildError::InvalidLocale { .. }]
    ));
    assert!(matches!(
        eager.prepare(),
        Err(BundleBuildError::InvalidLocale { .. })
    ));
    assert!(matches!(
        lazy.validate(),
        Err(BundleBuildError::InvalidLocale { .. })
    ));

    const CLEAN: &[(&str, &str)] = &[(VALID, "title = Slovenian\n"), ("en", "title = English\n")];
    let eager = UiMessages::new(INVALID, CLEAN);
    let lazy = LazyUiMessages::new(INVALID, CLEAN);
    assert_eq!(eager.t(None, "title", "fallback"), "English");
    assert_eq!(lazy.t(None, "title", "fallback"), "English");
    assert!(matches!(
        eager.prepare(),
        Err(BundleBuildError::InvalidDefaultLocale { .. })
    ));
    assert!(matches!(
        lazy.validate(),
        Err(BundleBuildError::InvalidDefaultLocale { .. })
    ));
}

#[test]
fn distinct_variants_and_variant_shaped_private_use_subtags_remain_valid() {
    assert_eq!(
        normalize_locale_tag("  sl_ROZAJ_biske  ").as_deref(),
        Some("sl-biske-rozaj"),
    );
    assert!(build_fluent_bundle("sl_ROZAJ_biske", "title = Valid\n").is_ok());
    assert_eq!(
        normalize_unicode_locale("de-1901-x-1901-1901").as_deref(),
        Some("de-1901-x-1901-1901"),
    );
    assert_eq!(
        normalize_locale_tag("de-1901-x-1901-1901").as_deref(),
        Some("de-1901"),
    );
    assert!(matches!(
        build_fluent_bundle("de-1901-x-1901-1901", "title = Valid\n"),
        Err(BundleBuildError::InvalidLocale { .. })
    ));
}
