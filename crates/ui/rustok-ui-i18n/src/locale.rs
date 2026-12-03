/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use icu_locale::{
    Direction as IcuDirection, Locale as IcuLocale, LocaleCanonicalizer, LocaleDirectionality,
    LocaleExpander, LocaleFallbacker,
};
use unic_langid::LanguageIdentifier;

use crate::error::BundleBuildError;

/// Maximum accepted raw locale-tag length in bytes, enforced before trimming
/// or underscore normalization.
///
/// Hosts that persist a canonical locale identity usually apply a narrower
/// storage bound on top of this (see `rustok_api::MAX_LOCALE_TAG_LEN`); making
/// this one public lets them check the parsing contract instead of guessing it.
pub const MAX_LOCALE_TAG_LEN: usize = 64;

/// The resolved writing direction for a valid locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextDirection {
    /// Left-to-right writing direction.
    LeftToRight,
    /// Right-to-left writing direction.
    RightToLeft,
}

fn parse_unicode_locale(locale: &str) -> Option<IcuLocale> {
    if locale.is_empty() || locale.len() > MAX_LOCALE_TAG_LEN {
        return None;
    }

    let trimmed = locale.trim();
    if trimmed.is_empty() {
        return None;
    }

    // ICU4X 2.x deliberately accepts BCP-47 separators only. Preserve the
    // compatibility policy of this crate by normalizing legacy underscore input
    // before parsing the complete Unicode locale, including extensions.
    let normalized = trimmed.replace('_', "-");
    let locale = parse_canonical_locale(&normalized)?;
    // An alias can add subtags. Never return a canonical identity that our
    // own bounded parsers would reject on the next lookup.
    (locale.to_string().len() <= MAX_LOCALE_TAG_LEN).then_some(locale)
}

// Both request and catalog identities must reject repeated authored variants
// before a language-identifier parser can silently sort/deduplicate them.
// The base identity ends at the first extension singleton: extension payload
// subtags are not base variants, even when they have the same spelling.
fn parse_canonical_locale(normalized: &str) -> Option<IcuLocale> {
    let mut variants: Vec<&str> = Vec::new();
    for subtag in normalized.split('-').skip(1).take_while(|subtag| subtag.len() != 1) {
        if unic_langid::subtags::Variant::from_bytes(subtag.as_bytes()).is_ok() {
            if variants.iter().any(|previous| previous.eq_ignore_ascii_case(subtag)) {
                return None;
            }
            variants.push(subtag);
        }
    }
    let mut locale = normalized.parse::<IcuLocale>().ok()?;
    LocaleCanonicalizer::new_extended().canonicalize(&mut locale);
    Some(locale)
}

fn icu_to_fluent_langid(locale: &IcuLocale) -> Option<LanguageIdentifier> {
    // Fluent 0.16 uses unic-langid. Keep that dependency type behind this module
    // while ICU4X owns full-locale parsing, aliases, and likely-subtag data.
    locale.id.to_string().parse().ok()
}

fn parse_locale_tag(locale: &str) -> Option<LanguageIdentifier> {
    parse_unicode_locale(locale)
        .as_ref()
        .and_then(icu_to_fluent_langid)
}

pub(crate) fn parse_language_identifier(
    locale: &str,
) -> Result<LanguageIdentifier, BundleBuildError> {
    if locale.len() > MAX_LOCALE_TAG_LEN {
        return Err(BundleBuildError::LocaleTooLong {
            length: locale.len(),
            max_len: MAX_LOCALE_TAG_LEN,
        });
    }

    let trimmed = locale.trim();
    let normalized = trimmed.replace('_', "-");
    let invalid = |source| BundleBuildError::InvalidLocale {
        locale: locale.to_string(),
        source,
    };
    // Keep the extension-free declaration contract and its existing error
    // type, but canonicalize the original input through the same ICU path
    // as requests. Do not fall back to an identity ICU rejected.
    normalized.parse::<LanguageIdentifier>().map_err(invalid)?;
    let canonical = parse_canonical_locale(&normalized).ok_or_else(|| {
        invalid(unic_langid::parser::ParserError::InvalidSubtag.into())
    })?;
    let langid = icu_to_fluent_langid(&canonical).ok_or_else(|| {
        invalid(unic_langid::parser::ParserError::InvalidSubtag.into())
    })?;
    let length = langid.to_string().len();
    if length > MAX_LOCALE_TAG_LEN {
        return Err(BundleBuildError::LocaleTooLong {
            length,
            max_len: MAX_LOCALE_TAG_LEN,
        });
    }
    Ok(langid)
}

/// Normalizes the admin UI effective locale to either "ru" or "en".
///
/// If `locale` is absent, invalid, or not Russian, defaults to `"en"`.
///
/// # Known limitation
///
/// This is host policy that predates the world-locale contract and collapses
/// every request to a two-language admin. It contradicts this crate's own
/// boundary rule ("do not own the host's supported-locale policy here") and
/// exists only for the packages that have not migrated to a Fluent catalog.
/// New code must consume the host's effective locale instead.
pub fn normalize_admin_locale(locale: Option<&str>) -> &'static str {
    let Some(locale) = locale.and_then(normalize_locale_tag) else {
        return "en";
    };

    if locale
        .split('-')
        .next()
        .is_some_and(|language| language.eq_ignore_ascii_case("ru"))
    {
        "ru"
    } else {
        "en"
    }
}

/// Parses and canonicalizes a complete Unicode locale identifier.
///
/// Language aliases are resolved with ICU4X/CLDR data and well-formed Unicode,
/// transformed, and private-use extensions are preserved. Underscore separators
/// are accepted for compatibility and serialized as canonical hyphens.
///
/// The input is bounded to 64 bytes before trimming and normalization.
pub fn normalize_unicode_locale(locale: &str) -> Option<String> {
    parse_unicode_locale(locale).map(|locale| locale.to_string())
}

/// Maps a complete Unicode locale to its canonical Fluent catalog identity.
///
/// Fluent 0.16 catalogs are keyed by a `LanguageIdentifier` (language, script,
/// region, and variants), not by formatting preferences. Valid Unicode,
/// transformed, and private-use extensions are therefore parsed and deliberately
/// removed *after* validation instead of causing the whole locale request to be
/// rejected. Deprecated language/region aliases are canonicalized with ICU4X.
/// Use [`normalize_unicode_locale`] when extension preferences must be retained
/// for date, number, calendar, or collation services.
///
/// Raw inputs longer than 64 bytes are rejected before trimming or normalization
/// work. Oversized request work therefore remains bounded.
pub fn normalize_locale_tag(locale: &str) -> Option<String> {
    parse_locale_tag(locale).map(|langid| langid.to_string())
}

/// Returns the CLDR writing direction for a complete Unicode locale.
///
/// Missing scripts are inferred from language/region likely-subtag data. Invalid
/// or unknown locale identities return `None` rather than silently assuming LTR.
pub fn locale_text_direction(locale: &str) -> Option<TextDirection> {
    let locale = parse_unicode_locale(locale)?;
    match LocaleDirectionality::new_extended().get(&locale.id) {
        Some(IcuDirection::LeftToRight) => Some(TextDirection::LeftToRight),
        Some(IcuDirection::RightToLeft) => Some(TextDirection::RightToLeft),
        _ => None,
    }
}

/// Generates a deduplicated ordered list of locale fallback candidates.
///
/// Order of precedence:
/// 1. Requested catalog locale from most-specific to least-specific.
/// 2. If a request has a region but no script, CLDR likely-subtag data adds the
///    inferred script branch before the base language (`zh-TW` -> `zh-Hant`).
///    Same-language CLDR regional parents precede generic language/script parents.
/// 3. Valid extension-free default locale from most-specific to least-specific.
/// 4. Canonical platform fallback (`"en"`).
///
/// Variant subtags are treated as one unordered specificity layer. `unic_langid`
/// canonicalizes variants as an ordered set, so peeling the serialized tag one
/// hyphen at a time can manufacture an arbitrary partial-variant parent. The
/// fallback therefore removes all variants together before region and script.
/// Valid locale extensions are ignored for catalog selection only after the full
/// locale has been parsed and validated.
pub fn locale_candidates(locale: Option<&str>, default_locale: &str) -> Vec<String> {
    let mut candidates = Vec::new();

    push_locale_candidate_internal(&mut candidates, locale);
    // A configured default is a catalog declaration, not a request locale.
    // Invalid declarations must not become usable via extension projection.
    if let Ok(langid) = parse_language_identifier(default_locale) {
        push_langid_candidates(&mut candidates, langid);
    }
    push_locale_candidate_internal(&mut candidates, Some("en"));

    candidates
}

/// Returns the structural fallback chain of a single locale, most specific
/// first, without appending a default locale or the platform `"en"`.
///
/// This is the primitive behind [`locale_candidates`]. It exists so hosts that
/// already own their own precedence list (tenant policy, runtime locale
/// context, stored translation lookup) can share one chain instead of
/// reimplementing "strip everything after the first hyphen", which skips the
/// script layer and resolves `zh-Hant-TW` straight to `zh`.
pub fn locale_fallback_chain(locale: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    push_locale_candidate_internal(&mut candidates, Some(locale));
    candidates
}

fn push_locale_candidate_internal(candidates: &mut Vec<String>, locale: Option<&str>) {
    let Some(langid) = locale.and_then(parse_locale_tag) else {
        return;
    };
    push_langid_candidates(candidates, langid);
}

fn push_langid_candidates(candidates: &mut Vec<String>, mut langid: LanguageIdentifier) {
    // Keep literal unknown-marker keys first, then treat Zzzz/ZZ as absent
    // for fallback inference just as the Dart locale owner does.
    push_langid_candidate(candidates, &langid);
    let mut removed_unknown_marker = false;
    if langid
        .script
        .as_ref()
        .is_some_and(|script| script.to_string() == "Zzzz")
    {
        langid.script = None;
        removed_unknown_marker = true;
    }
    if langid
        .region
        .as_ref()
        .is_some_and(|region| region.to_string() == "ZZ")
    {
        langid.region = None;
        removed_unknown_marker = true;
    }
    if removed_unknown_marker {
        push_langid_candidate(candidates, &langid);
    }

    // A region has a likely script even when it agrees with the language's
    // default (for example en-GB -> en-Latn-GB). Keep this branch symmetric:
    // scriptless requests may find explicit-script catalogs, and an explicit
    // script that matches the region may find its scriptless equivalent.
    let regional_script = langid
        .region
        .as_ref()
        .and_then(|_| regional_script_branch(&langid));

    push_regional_equivalent(candidates, &langid, regional_script.as_ref());

    if langid.variants().next().is_some() {
        langid.clear_variants();
        push_langid_candidate(candidates, &langid);
        push_regional_equivalent(candidates, &langid, regional_script.as_ref());
    }

    if langid.region.is_some() {
        // Parent-locale data is keyed by the CLDR-equivalent regional spelling.
        // If the authored script is the region's likely script, use that
        // scriptless spelling for parent lookup (e.g. en-Latn-GB -> en-GB).
        let mut parent_locale = langid.clone();
        if langid.script.is_some()
            && langid.script
                == regional_script
                    .as_ref()
                    .and_then(|locale| locale.script.clone())
        {
            parent_locale.script = None;
        }
        push_cldr_regional_parents(candidates, &parent_locale);
    }

    let mut script_parent = if langid.script.is_some() {
        Some(langid.clone())
    } else {
        regional_script
    };
    if let Some(script_parent) = script_parent.as_mut() {
        script_parent.region = None;
        push_langid_candidate(candidates, script_parent);
    }

    if langid.region.is_some() {
        langid.region = None;
        push_langid_candidate(candidates, &langid);
    }

    if langid.script.is_some() {
        langid.script = None;
        push_langid_candidate(candidates, &langid);
    }
}

// Returns the likely script for this language/region pair without allowing
// maximization to replace an unknown language with an unrelated likely one.
fn regional_script_branch(langid: &LanguageIdentifier) -> Option<LanguageIdentifier> {
    let expander = LocaleExpander::new_extended();
    let mut regional = langid
        .to_string()
        .parse::<icu_locale::LanguageIdentifier>()
        .ok()?;
    let original_language = regional.language;
    regional.script = None;
    regional.variants.clear();
    expander.maximize(&mut regional);

    if regional.language != original_language || regional.script.is_none() {
        return None;
    }
    regional.to_string().parse().ok()
}

// Adds only an equivalent spelling: an explicit script may be removed only
// when it is the script CLDR assigns to the same region.
fn push_regional_equivalent(
    candidates: &mut Vec<String>,
    langid: &LanguageIdentifier,
    regional_script: Option<&LanguageIdentifier>,
) {
    let Some(regional_script) = regional_script else {
        return;
    };

    if langid.script.is_none() {
        let mut equivalent = langid.clone();
        equivalent.script = regional_script.script.clone();
        push_langid_candidate(candidates, &equivalent);
    } else if langid.script == regional_script.script {
        let mut equivalent = langid.clone();
        equivalent.script = None;
        push_langid_candidate(candidates, &equivalent);
    }
}

/// Use compiled CLDR regional inheritance without allowing ICU data fallback
/// to introduce another message language (e.g. hi-Latn to en-IN).
fn push_cldr_regional_parents(candidates: &mut Vec<String>, langid: &LanguageIdentifier) {
    let Ok(locale) = langid.to_string().parse::<IcuLocale>() else {
        return;
    };
    let fallbacker = LocaleFallbacker::new().for_config(Default::default());
    let mut fallback = fallbacker.fallback_for(locale.into());

    // The normalized initial data locale is not a parent.
    while !fallback.get().is_unknown() {
        fallback.step();
        if fallback.get().is_unknown() {
            break;
        }
        let Ok(parent) = fallback.get().to_string().parse::<LanguageIdentifier>() else {
            break;
        };
        if parent.language != langid.language || parent.region.is_none() {
            break;
        }
        if parent.region == langid.region {
            continue;
        }
        if parent.script.is_none()
            && let Some(inferred) = infer_script(&parent)
        {
            push_langid_candidate(candidates, &inferred);
        }
        push_langid_candidate(candidates, &parent);
    }
}

fn infer_script(langid: &LanguageIdentifier) -> Option<LanguageIdentifier> {
    let expander = LocaleExpander::new_extended();
    let mut regional = langid
        .to_string()
        .parse::<icu_locale::LanguageIdentifier>()
        .ok()?;
    let original_language = regional.language;
    let mut language = regional.clone();
    language.region = None;

    expander.maximize(&mut regional);
    expander.maximize(&mut language);

    // Regional script branches for ordinary requests are handled separately.
    // Here, add a branch only when a CLDR regional parent changes the language's
    // usual script, avoiding redundant script-qualified parent candidates.
    if regional.language != original_language
        || regional.script.is_none()
        || regional.script == language.script
    {
        return None;
    }
    regional.to_string().parse().ok()
}

/// Pushes a normalized locale and its progressively less-specific structural
/// parents to the candidate list.
#[deprecated(
    since = "0.1.0",
    note = "Use `locale_candidates` instead. This internal helper will be made private before 1.0."
)]
pub fn push_locale_candidate(candidates: &mut Vec<String>, locale: Option<&str>) {
    push_locale_candidate_internal(candidates, locale);
}

fn push_langid_candidate(candidates: &mut Vec<String>, langid: &LanguageIdentifier) {
    let locale = langid.to_string();
    if locale.len() <= MAX_LOCALE_TAG_LEN {
        push_unique_internal(candidates, &locale);
    }
}

fn push_unique_internal(candidates: &mut Vec<String>, locale: &str) {
    if !candidates.iter().any(|candidate| candidate == locale) {
        candidates.push(locale.to_string());
    }
}

/// Appends `locale` to `candidates` only if not already present.
#[deprecated(
    since = "0.1.0",
    note = "Internal helper; will be made private before 1.0."
)]
pub fn push_unique(candidates: &mut Vec<String>, locale: &str) {
    push_unique_internal(candidates, locale);
}
