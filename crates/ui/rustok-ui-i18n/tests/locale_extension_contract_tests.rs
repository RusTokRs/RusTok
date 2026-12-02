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
        vec!["en-US", "en", "fr-CA", "fr"]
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
    const BUNDLES: &[(&str, &str)] = &[
        ("en", "title = English\n"),
        ("fr-CA", "title = Français\n"),
    ];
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
