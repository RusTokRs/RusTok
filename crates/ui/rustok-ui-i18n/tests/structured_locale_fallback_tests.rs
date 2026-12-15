/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use rustok_ui_i18n::{locale_candidates, normalize_locale_tag};

#[test]
fn multi_variant_fallback_drops_variant_set_instead_of_sorted_suffixes() {
    // unic_langid canonicalizes variants as an ordered set, so the normalized
    // spelling differs from the input order.
    assert_eq!(
        normalize_locale_tag("sl-rozaj-biske"),
        Some("sl-biske-rozaj".to_string())
    );

    assert_eq!(
        locale_candidates(Some("sl-rozaj-biske"), "en"),
        vec!["sl-biske-rozaj", "sl", "en"]
    );
}

#[test]
fn regional_script_equivalents_are_symmetric_without_crossing_scripts() {
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("en-Latn-GB"),
        vec![
            "en-Latn-GB",
            "en-GB",
            "en-001",
            "en-Latn-001",
            "en-Latn",
            "en"
        ]
    );
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("ru-RU"),
        vec!["ru-RU", "ru-Cyrl-RU", "ru-Cyrl", "ru"]
    );
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("az-Latn-IR"),
        vec!["az-Latn-IR", "az-Latn", "az"]
    );
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("zh-Hant-TW"),
        vec!["zh-Hant-TW", "zh-TW", "zh-Hant", "zh"]
    );
}

#[test]
fn unknown_script_and_region_markers_keep_exact_keys_but_do_not_block_fallback() {
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("pa-Zzzz-PK"),
        vec!["pa-Zzzz-PK", "pa-PK", "pa-Arab-PK", "pa-Arab", "pa"]
    );
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("en-ZZ"),
        vec!["en-ZZ", "en"]
    );
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("en-Zzzz-ZZ"),
        vec!["en-Zzzz-ZZ", "en"]
    );
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("pa-Arab-ZZ"),
        vec!["pa-Arab-ZZ", "pa-Arab", "pa"]
    );
    assert_eq!(
        rustok_ui_i18n::locale_fallback_chain("qaa-Zzzz-AQ"),
        vec!["qaa-Zzzz-AQ", "qaa-AQ", "qaa"]
    );
}

#[test]
fn structural_fallback_preserves_script_region_order() {
    assert_eq!(
        locale_candidates(Some("zh-Hant-TW"), "en-GB"),
        vec![
            "zh-Hant-TW",
            "zh-TW",
            "zh-Hant",
            "zh",
            "en-GB",
            "en-Latn-GB",
            "en-001",
            "en-Latn-001",
            "en-Latn",
            "en",
        ]
    );
    assert_eq!(
        locale_candidates(Some("sr-Latn-RS-revised"), "en"),
        vec!["sr-Latn-RS-revised", "sr-Latn-RS", "sr-Latn", "sr", "en"]
    );
}

#[test]
fn single_variant_fallback_remains_compatible() {
    assert_eq!(
        locale_candidates(Some("de-DE-1901"), "en-GB"),
        vec![
            "de-DE-1901",
            "de-Latn-DE-1901",
            "de-DE",
            "de-Latn-DE",
            "de-Latn",
            "de",
            "en-GB",
            "en-Latn-GB",
            "en-001",
            "en-Latn-001",
            "en-Latn",
            "en",
        ]
    );
}

#[test]
fn cldr_regional_parents_precede_generic_language_and_default() {
    use rustok_ui_i18n::{LazyUiMessages, UiMessages};

    for (requested, parent, generic) in [
        ("es-MX", "es-419", "es"),
        ("en-GB", "en-001", "en"),
        ("pt-AO", "pt-PT", "pt"),
        ("zh-Hant-MO", "zh-Hant-HK", "zh-Hant"),
        ("zh-MO", "zh-Hant-HK", "zh-Hant"),
    ] {
        let candidates = locale_candidates(Some(requested), "en");
        let parent_index = candidates
            .iter()
            .position(|tag| tag == parent)
            .unwrap_or_else(|| panic!("{requested} must include {parent}: {candidates:?}"));
        let generic_index = candidates
            .iter()
            .position(|tag| tag == generic)
            .expect("generic structural parent must be present");
        assert_eq!(candidates[0], requested);
        assert!(parent_index < generic_index, "{candidates:?}");
    }

    const BUNDLES: &[(&str, &str)] = &[
        ("en", "title = English\nother = Other\n"),
        ("es", "title = Español\n"),
        ("es-419", "title = Latinoamérica\n"),
        ("es-MX", "other = México\n"),
    ];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog must validate");
    for resolved in [
        prepared.try_format_with_locale(Some("es-MX"), "title", None),
        eager.try_format_with_locale(Some("es-MX"), "title", None),
        lazy.try_format_with_locale(Some("es-MX"), "title", None),
        eager
            .for_locale(Some("es-MX"))
            .try_format_with_locale("title", None),
        lazy.for_locale(Some("es-MX"))
            .try_format_with_locale("title", None),
    ] {
        let resolved = resolved.expect("regional fallback must resolve");
        assert_eq!(resolved.locale(), "es-419");
        assert_eq!(resolved.value(), "Latinoamérica");
    }
}

#[test]
fn regional_inheritance_does_not_introduce_unrelated_languages() {
    let candidates = locale_candidates(Some("hi-Latn-IN"), "fr");
    assert!(
        !candidates
            .iter()
            .any(|tag| tag == "en-IN" || tag == "en-001")
    );
    assert_eq!(candidates.last().map(String::as_str), Some("en"));

    let conflicting_script = locale_candidates(Some("en-Cyrl-GB"), "en");
    assert!(!conflicting_script.iter().any(|tag| tag == "en-001"));

    let unknown = locale_candidates(Some("und-TW"), "en");
    assert!(!unknown.iter().any(|tag| tag.starts_with("zh")));
}

#[test]
fn regional_parent_equivalents_precede_broader_catalogs() {
    use rustok_ui_i18n::locale_fallback_chain;

    for (requested, parent, equivalent, broader) in [
        ("en-GB", "en-001", "en-Latn-001", "en"),
        ("en-AT", "en-150", "en-Latn-150", "en-001"),
        ("es-MX", "es-419", "es-Latn-419", "es"),
        ("pt-AO", "pt-PT", "pt-Latn-PT", "pt"),
        ("zh-Hant-MO", "zh-Hant-HK", "zh-HK", "zh-Hant"),
    ] {
        let chain = locale_fallback_chain(requested);
        let position = |locale: &str| {
            chain
                .iter()
                .position(|candidate| candidate == locale)
                .unwrap_or_else(|| panic!("{requested}: missing {locale} in {chain:?}"))
        };
        assert!(position(parent) < position(equivalent), "{chain:?}");
        assert!(position(equivalent) < position(broader), "{chain:?}");
    }

    let conflicting = locale_fallback_chain("en-Cyrl-GB");
    assert!(!conflicting.iter().any(|tag| tag == "en-Latn-001"));
}

#[test]
fn regional_parent_equivalent_resolves_in_eager_lazy_and_prepared_catalogs() {
    use rustok_ui_i18n::{LazyUiMessages, UiMessages};

    const BUNDLES: &[(&str, &str)] = &[
        ("en", "title = English"),
        ("en-001", "title = World English"),
        ("en-Latn-150", "title = European English"),
    ];
    let eager = UiMessages::new("en", BUNDLES);
    let lazy = LazyUiMessages::new("en", BUNDLES);
    let prepared = eager.prepare().expect("catalog must validate");

    for resolved in [
        eager.try_format_with_locale(Some("en-AT"), "title", None),
        lazy.try_format_with_locale(Some("en-AT"), "title", None),
        prepared.try_format_with_locale(Some("en-AT"), "title", None),
    ] {
        let resolved = resolved.expect("equivalent regional parent must resolve");
        assert_eq!(resolved.locale(), "en-Latn-150");
        assert_eq!(resolved.value(), "European English");
    }
}

#[test]
fn undetermined_language_keeps_only_its_exact_catalog_identity() {
    use rustok_ui_i18n::locale_fallback_chain;

    for (requested, expected) in [
        ("und", "und"),
        ("und-CA", "und-CA"),
        ("und-Arab-IR", "und-Arab-IR"),
        ("und-Zzzz-ZZ", "und-Zzzz-ZZ"),
        ("und-CA-u-nu-latn", "und-CA"),
    ] {
        assert_eq!(locale_fallback_chain(requested), vec![expected]);
        assert_eq!(
            locale_candidates(Some(requested), "fr"),
            vec![expected, "fr", "en"]
        );
    }
    assert_eq!(locale_candidates(None, "und-CA"), vec!["und-CA", "en"]);
}
