use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use thiserror::Error;

/// One language in the configured locale policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalePolicyEntry {
    pub locale: TenantLocale,
    pub name: String,
    pub native_name: String,
    pub is_default: bool,
    pub is_enabled: bool,
    pub fallback_locale: Option<TenantLocale>,
}

/// Read-only language settings for the current operation. The host verifies
/// the owner response before exposing this snapshot to application code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalePolicy {
    pub revision: i64,
    pub default_locale: TenantLocale,
    pub locales: Vec<LocalePolicyEntry>,
}

impl LocalePolicy {
    /// Validate a complete snapshot before selecting any enabled languages.
    /// Only consumers with explicit support for legacy default-only settings
    /// may handle an empty list separately.
    pub fn validate(&self) -> Result<(), crate::PortError> {
        if self.revision < 0 {
            return Err(crate::PortError::invariant_violation(
                "locale.invalid_revision",
                "Locale policy revision must be non-negative",
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut default_enabled = false;
        for entry in &self.locales {
            if !seen.insert(entry.locale.as_str()) {
                return Err(crate::PortError::invariant_violation(
                    "locale.duplicate_language",
                    "Locale policy contains duplicate languages",
                ));
            }
            if entry.is_default != (entry.locale == self.default_locale) {
                return Err(crate::PortError::invariant_violation(
                    "locale.inconsistent_default",
                    "Locale policy has inconsistent default markers",
                ));
            }
            if entry.is_default {
                default_enabled = entry.is_enabled;
            }
        }
        if !default_enabled {
            return Err(crate::PortError::invariant_violation(
                "locale.default_unavailable",
                "Locale policy requires one enabled default language",
            ));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
pub trait LocalePolicyPort: Send + Sync {
    async fn read_locale_policy(
        &self,
        context: crate::PortContext,
    ) -> Result<LocalePolicy, crate::PortError>;
}

/// Language authority for an active storefront. Kept distinct from the
/// general authoring policy so a withheld storefront cannot inherit it.
#[derive(Clone)]
pub struct StorefrontLanguages(pub std::sync::Arc<dyn LocalePolicyPort>);

/// Select the highest-quality runtime-admissible locale using the shared HTTP parser.
pub fn extract_locale_tag_from_header(header: Option<&str>) -> Option<String> {
    RuntimeLocalePreferences::from_accept_language(header?)
        .preferred_locale()
        .map(str::to_owned)
}

/// Ranked, canonical runtime preferences, including browser exclusions.
/// Explicit choices do not inherit browser exclusions or wildcard policy.
#[derive(Debug, Clone, Default)]
pub struct RuntimeLocalePreferences {
    ranges: Vec<(Option<RuntimeLocale>, u16)>,
}

impl RuntimeLocalePreferences {
    pub fn explicit(locale: Option<&str>) -> Self {
        Self {
            ranges: locale
                .and_then(|locale| RuntimeLocale::new(locale).ok())
                .map(|locale| (Some(locale), 1000))
                .into_iter()
                .collect(),
        }
    }

    pub fn from_accept_language(header: &str) -> Self {
        let mut ranges = Vec::new();
        for preference in rustok_ui_i18n::parse_accept_language(header) {
            let locale = match preference.locale() {
                Some(raw) => match RuntimeLocale::new(raw) {
                    Ok(locale) => Some(locale),
                    Err(_) => continue,
                },
                None => None,
            };
            // The shared parser sorts by descending quality, then wire order.
            // Canonical duplicates (including aliases/extensions) keep the
            // highest quality and the earliest occurrence at that quality.
            if !ranges.iter().any(|(existing, _)| existing == &locale) {
                ranges.push((locale, preference.quality_thousandths()));
            }
        }
        Self { ranges }
    }

    /// Positive ranges in quality order; None denotes a positive wildcard.
    pub fn ranked(&self) -> impl Iterator<Item = Option<&str>> {
        self.ranges
            .iter()
            .filter(|(_, quality)| *quality != 0)
            .map(|(locale, _)| locale.as_ref().map(RuntimeLocale::as_str))
    }

    pub fn preferred_locale(&self) -> Option<&str> {
        self.ranked().flatten().next()
    }

    // Candidates are canonical runtime identities supplied by the host.
    // A more specific named range overrides a broader range; wildcard
    // applies only if no named range matches on a subtag boundary.
    fn named_quality(&self, candidate: &str) -> Option<u16> {
        self.ranges
            .iter()
            .filter_map(|(locale, quality)| {
                let range = locale.as_ref()?.as_str();
                (candidate == range
                    || candidate
                        .strip_prefix(range)
                        .is_some_and(|tail| tail.starts_with('-')))
                .then_some((range.len(), *quality))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, quality)| quality)
    }

    /// Whether a canonical candidate is not explicitly excluded.
    pub fn allows(&self, candidate: &str) -> bool {
        self.named_quality(candidate).or_else(|| {
            self.ranges
                .iter()
                .find(|(locale, _)| locale.is_none())
                .map(|(_, quality)| *quality)
        }) != Some(0)
    }

    /// Whether a canonical candidate is covered by a positive wildcard.
    pub fn matches_wildcard(&self, candidate: &str) -> bool {
        self.named_quality(candidate).is_none()
            && self
                .ranges
                .iter()
                .any(|(locale, quality)| locale.is_none() && *quality != 0)
    }
}

mod selection;

pub use selection::{
    ResolvedLocale, available_locales_from, normalize_locale_code, resolve_by_locale,
    resolve_by_locale_with_fallback,
};

pub const PLATFORM_FALLBACK_LOCALE: &str = "en";
pub const UNKNOWN_PROVENANCE_LOCALE: &str = "und";

/// Maximum length of the canonical, extension-free locale identity exposed by
/// the host/API layer. This matches the platform's locale storage width.
pub const MAX_LOCALE_TAG_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LocaleTypeError {
    #[error("invalid locale tag '{value}'")]
    InvalidTag { value: String },
    #[error("storage-only locale 'und' cannot be used as a {kind} locale")]
    UnknownProvenanceNotAllowed { kind: &'static str },
}

fn normalize_typed_locale(
    raw: &str,
    kind: &'static str,
    allow_unknown_provenance: bool,
) -> Result<String, LocaleTypeError> {
    let normalized = normalize_locale_tag(raw).ok_or_else(|| LocaleTypeError::InvalidTag {
        value: raw.to_string(),
    })?;
    if !allow_unknown_provenance && normalized == UNKNOWN_PROVENANCE_LOCALE {
        return Err(LocaleTypeError::UnknownProvenanceNotAllowed { kind });
    }
    Ok(normalized)
}

macro_rules! define_locale_type {
    ($name:ident, $kind:literal, $allow_unknown_provenance:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(raw: impl AsRef<str>) -> Result<Self, LocaleTypeError> {
                normalize_typed_locale(raw.as_ref(), $kind, $allow_unknown_provenance).map(Self)
            }

            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }

            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.as_str())
            }
        }

        impl FromStr for $name {
            type Err = LocaleTypeError;

            fn from_str(raw: &str) -> Result<Self, Self::Err> {
                Self::new(raw)
            }
        }

        impl TryFrom<String> for $name {
            type Error = LocaleTypeError;

            fn try_from(raw: String) -> Result<Self, Self::Error> {
                Self::new(raw)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = LocaleTypeError;

            fn try_from(raw: &str) -> Result<Self, Self::Error> {
                Self::new(raw)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let raw = String::deserialize(deserializer)?;
                Self::new(raw).map_err(D::Error::custom)
            }
        }
    };
}

define_locale_type!(RuntimeLocale, "runtime", false);
define_locale_type!(TenantLocale, "tenant", false);
define_locale_type!(StoredLocale, "stored", true);

impl StoredLocale {
    pub fn is_unknown_provenance(&self) -> bool {
        self.as_str() == UNKNOWN_PROVENANCE_LOCALE
    }
}

impl From<TenantLocale> for RuntimeLocale {
    fn from(locale: TenantLocale) -> Self {
        Self(locale.into_inner())
    }
}

impl From<TenantLocale> for StoredLocale {
    fn from(locale: TenantLocale) -> Self {
        Self(locale.into_inner())
    }
}

impl From<RuntimeLocale> for StoredLocale {
    fn from(locale: RuntimeLocale) -> Self {
        Self(locale.into_inner())
    }
}

pub fn normalize_locale_tag(raw: &str) -> Option<String> {
    let normalized = rustok_ui_i18n::normalize_locale_tag(raw)?;
    (normalized.len() <= MAX_LOCALE_TAG_LEN).then_some(normalized)
}

pub fn is_valid_locale_tag(raw: &str) -> bool {
    normalize_locale_tag(raw).is_some()
}

pub fn locale_primary_language(raw: &str) -> Option<String> {
    normalize_locale_tag(raw).and_then(|value| {
        value
            .split_once('-')
            .map(|(language, _)| language.to_string())
            .or(Some(value))
    })
}

pub fn locale_tags_match(left: &str, right: &str) -> bool {
    match (normalize_locale_tag(left), normalize_locale_tag(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

pub fn push_locale_candidate(
    candidates: &mut Vec<String>,
    locale: Option<&str>,
    include_language_fallback: bool,
) {
    let Some(normalized) = locale.and_then(normalize_locale_tag) else {
        return;
    };

    if !include_language_fallback {
        if !candidates.iter().any(|candidate| candidate == &normalized) {
            candidates.push(normalized);
        }
        return;
    }

    // Share the platform fallback chain with UI catalog lookup. Peeling only
    // the primary language made stored-translation lookup skip the script
    // layer, so UI copy and content could resolve to different languages for
    // the same request.
    for candidate in rustok_ui_i18n::locale_fallback_chain(normalized.as_str()) {
        if !candidates.iter().any(|existing| existing == &candidate) {
            candidates.push(candidate);
        }
    }
}

pub fn build_locale_candidates<'a>(
    locales: impl IntoIterator<Item = Option<&'a str>>,
    include_language_fallback: bool,
) -> Vec<String> {
    let mut candidates = Vec::new();
    for locale in locales {
        push_locale_candidate(&mut candidates, locale, include_language_fallback);
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::{
        RuntimeLocale, RuntimeLocalePreferences, StoredLocale, TenantLocale,
        UNKNOWN_PROVENANCE_LOCALE, build_locale_candidates, extract_locale_tag_from_header,
        is_valid_locale_tag, locale_primary_language, locale_tags_match, normalize_locale_tag,
    };

    #[test]
    fn normalize_locale_tag_uses_canonical_unicode_i18n_identity() {
        assert_eq!(normalize_locale_tag("ru"), Some("ru".to_string()));
        assert_eq!(normalize_locale_tag("ru_ru"), Some("ru-RU".to_string()));
        assert_eq!(normalize_locale_tag("pt_br"), Some("pt-BR".to_string()));
        assert_eq!(normalize_locale_tag("zh-hant"), Some("zh-Hant".to_string()));
        assert_eq!(normalize_locale_tag("es-419"), Some("es-419".to_string()));
        assert_eq!(
            normalize_locale_tag("iw-IL-u-ca-hebrew"),
            Some("he-IL".to_string())
        );
    }

    #[test]
    fn normalize_locale_tag_rejects_invalid_values() {
        assert_eq!(normalize_locale_tag(""), None);
        assert_eq!(normalize_locale_tag("e"), None);
        assert_eq!(normalize_locale_tag("en-*"), None);
        assert_eq!(normalize_locale_tag("12"), None);
    }

    #[test]
    fn locale_candidates_preserve_priority_across_the_shared_locale_chain() {
        let locales = [Some("pt-BR"), Some("en"), Some("pt_br")];

        // Exact locale first, then the inferred script before primary-language
        // fallback. The canonical alias must not add another copy of the chain.
        assert_eq!(
            build_locale_candidates(locales, true),
            ["pt-BR", "pt-Latn-BR", "pt-Latn", "pt", "en"]
        );
        assert_eq!(build_locale_candidates(locales, false), ["pt-BR", "en"]);
    }

    #[test]
    fn locale_primary_language_uses_normalized_language() {
        assert_eq!(locale_primary_language("zh-hant").as_deref(), Some("zh"));
    }

    #[test]
    fn locale_tags_match_compares_canonical_forms() {
        assert!(locale_tags_match("pt_br", "pt-BR"));
        assert!(is_valid_locale_tag("zh-Hant"));
        assert!(!locale_tags_match("", ""));
        assert!(!locale_tags_match("en-*", "12"));
        assert!(locale_tags_match("UND", "und"));
    }

    #[test]
    fn accept_language_prefers_highest_quality_valid_tag() {
        assert_eq!(
            extract_locale_tag_from_header(Some("en-US;q=0.5, ru-RU;q=0.9")),
            Some("ru-RU".to_string())
        );
        assert_eq!(
            extract_locale_tag_from_header(Some("iw-IL-u-ca-hebrew;q=0.9, en;q=0.5")),
            Some("he-IL".to_string())
        );
        assert_eq!(
            extract_locale_tag_from_header(Some("fr;q=NaN, en;q=0.5")),
            Some("en".to_string())
        );
        assert_eq!(extract_locale_tag_from_header(Some("en;q=0")), None);
        assert_eq!(
            extract_locale_tag_from_header(Some("und, fr;q=0.8")).as_deref(),
            Some("fr")
        );
        assert_eq!(extract_locale_tag_from_header(Some("und")), None);
    }

    #[test]
    fn browser_exclusions_use_canonical_identity_and_most_specific_range() {
        let preferences = RuntimeLocalePreferences::from_accept_language(
            "fr;q=0, fr-CA, iw;q=0, de;q=0.1, de;q=0, *;q=0",
        );
        assert!(preferences.allows("fr-CA"));
        assert!(preferences.allows("fr-CA-posix"));
        assert!(!preferences.allows("fr"));
        assert!(!preferences.allows("fr-FR"));
        assert!(!preferences.allows("he-IL"));
        assert!(preferences.allows("de"));
        assert!(!preferences.allows("en"));
        assert!(!preferences.matches_wildcard("en"));

        let preferences = RuntimeLocalePreferences::from_accept_language("de;q=0.3, *");
        assert!(preferences.matches_wildcard("en"));
        assert!(!preferences.matches_wildcard("de-DE"));
        assert!(RuntimeLocalePreferences::explicit(Some("fr")).allows("en"));
    }

    #[test]
    fn typed_locales_separate_runtime_policy_from_storage_provenance() {
        assert_eq!(RuntimeLocale::new("pt_br").unwrap().as_str(), "pt-BR");
        assert_eq!(TenantLocale::new("zh-hant").unwrap().as_str(), "zh-Hant");
        assert_eq!(
            RuntimeLocale::new("iw-IL-u-ca-hebrew").unwrap().as_str(),
            "he-IL"
        );
        assert!(RuntimeLocale::new(UNKNOWN_PROVENANCE_LOCALE).is_err());
        assert!(TenantLocale::new(UNKNOWN_PROVENANCE_LOCALE).is_err());

        let stored = StoredLocale::new(UNKNOWN_PROVENANCE_LOCALE).unwrap();
        assert!(stored.is_unknown_provenance());
    }

    #[test]
    fn typed_locale_deserialization_canonicalizes_and_rejects_und_for_runtime() {
        let runtime: RuntimeLocale = serde_json::from_str("\"pt_br\"").unwrap();
        assert_eq!(runtime.as_str(), "pt-BR");
        assert!(serde_json::from_str::<RuntimeLocale>("\"und\"").is_err());

        let stored: StoredLocale = serde_json::from_str("\"und\"").unwrap();
        assert!(stored.is_unknown_provenance());
    }
}
