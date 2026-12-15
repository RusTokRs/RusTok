use std::collections::BTreeSet;

use super::{PLATFORM_FALLBACK_LOCALE, RuntimeLocale, TenantLocale, normalize_locale_tag};

pub struct ResolvedLocale<'a, T> {
    pub item: Option<&'a T>,
    pub effective_locale: String,
}

pub fn resolve_by_locale<'a, T, F>(
    items: &'a [T],
    requested: &str,
    locale_of: F,
) -> ResolvedLocale<'a, T>
where
    F: Fn(&T) -> &str,
{
    resolve_by_locale_with_fallback(items, requested, None, locale_of)
}

pub fn resolve_by_locale_with_fallback<'a, T, F>(
    items: &'a [T],
    requested: &str,
    fallback_locale: Option<&str>,
    locale_of: F,
) -> ResolvedLocale<'a, T>
where
    F: Fn(&T) -> &str,
{
    let requested = RuntimeLocale::new(requested).ok();
    let fallback = fallback_locale.and_then(|locale| RuntimeLocale::new(locale).ok());
    let mut best: Option<(&T, (u8, RuntimeLocale))> = None;

    // Unknown provenance and malformed rows are not display translations.
    // Normalize once per row; rank the tenant and platform defaults ahead of
    // the deterministic lexical fallback, independently of database row order.
    for item in items {
        let Ok(locale) = RuntimeLocale::new(locale_of(item)) else {
            continue;
        };
        if requested.as_ref() == Some(&locale) {
            return ResolvedLocale {
                item: Some(item),
                effective_locale: locale.into_inner(),
            };
        }
        let rank = if fallback.as_ref() == Some(&locale) {
            0
        } else if locale.as_str() == PLATFORM_FALLBACK_LOCALE {
            1
        } else {
            2
        };
        let key = (rank, locale);
        if best.as_ref().is_none_or(|(_, current)| &key < current) {
            best = Some((item, key));
        }
    }

    if let Some((item, (_, locale))) = best {
        return ResolvedLocale {
            item: Some(item),
            effective_locale: locale.into_inner(),
        };
    }

    ResolvedLocale {
        item: None,
        effective_locale: requested
            .map(RuntimeLocale::into_inner)
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_owned()),
    }
}

pub fn available_locales_from<T, F>(items: &[T], locale_of: F) -> Vec<String>
where
    F: Fn(&T) -> &str,
{
    items
        .iter()
        .map(|item| normalized_locale_or_raw(locale_of(item)))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub fn normalize_locale_code(locale: &str) -> Option<String> {
    TenantLocale::new(locale).ok().map(TenantLocale::into_inner)
}

fn normalized_locale_or_raw(locale: &str) -> String {
    normalize_locale_tag(locale).unwrap_or_else(|| locale.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct LocalizedItem {
        locale: &'static str,
    }

    #[test]
    fn resolves_requested_locale_first() {
        let items = [
            LocalizedItem { locale: "en" },
            LocalizedItem { locale: "ru" },
        ];

        let resolved = resolve_by_locale(&items, "ru", |item| item.locale);

        assert_eq!(resolved.item.map(|item| item.locale), Some("ru"));
        assert_eq!(resolved.effective_locale, "ru");
    }

    #[test]
    fn resolves_platform_fallback_before_first_available() {
        let items = [
            LocalizedItem { locale: "de" },
            LocalizedItem { locale: "en" },
        ];

        let resolved = resolve_by_locale(&items, "ru", |item| item.locale);

        assert_eq!(resolved.item.map(|item| item.locale), Some("en"));
        assert_eq!(resolved.effective_locale, "en");
    }

    #[test]
    fn resolves_tenant_fallback_before_platform_fallback() {
        let items = [
            LocalizedItem { locale: "ru" },
            LocalizedItem { locale: "en" },
        ];

        let resolved =
            resolve_by_locale_with_fallback(&items, "de", Some("ru"), |item| item.locale);

        assert_eq!(resolved.item.map(|item| item.locale), Some("ru"));
        assert_eq!(resolved.effective_locale, "ru");
    }

    #[test]
    fn final_fallback_is_deterministic_by_normalized_locale() {
        let items = [
            LocalizedItem { locale: "fr" },
            LocalizedItem { locale: "de" },
        ];
        let reversed = [
            LocalizedItem { locale: "de" },
            LocalizedItem { locale: "fr" },
        ];

        let resolved = resolve_by_locale(&items, "ru", |item| item.locale);
        let reversed_resolved = resolve_by_locale(&reversed, "ru", |item| item.locale);

        assert_eq!(resolved.item.map(|item| item.locale), Some("de"));
        assert_eq!(resolved.effective_locale, "de");
        assert_eq!(reversed_resolved.item.map(|item| item.locale), Some("de"));
        assert_eq!(reversed_resolved.effective_locale, "de");
    }

    #[test]
    fn display_selection_never_uses_unknown_or_malformed_provenance() {
        let items = [
            LocalizedItem { locale: "und" },
            LocalizedItem { locale: "!" },
            LocalizedItem { locale: "zu" },
        ];
        for requested in ["und", "!", "fr"] {
            let resolved =
                resolve_by_locale_with_fallback(&items, requested, Some("und"), |item| item.locale);
            assert_eq!(resolved.item.map(|item| item.locale), Some("zu"));
            assert_eq!(resolved.effective_locale, "zu");
        }

        let resolved = resolve_by_locale(&items[..2], "fr", |item| item.locale);
        assert!(resolved.item.is_none());
        assert_eq!(resolved.effective_locale, "fr");

        let resolved = resolve_by_locale(&items[..2], "und", |item| item.locale);
        assert!(resolved.item.is_none());
        assert_eq!(resolved.effective_locale, "en");
    }

    #[test]
    fn available_locales_are_normalized_unique_and_sorted() {
        let items = [
            LocalizedItem { locale: "fr" },
            LocalizedItem { locale: " EN_us " },
            LocalizedItem { locale: "de" },
            LocalizedItem { locale: "fr" },
        ];

        assert_eq!(
            available_locales_from(&items, |item| item.locale),
            vec!["de".to_string(), "en-US".to_string(), "fr".to_string()]
        );
    }

    #[test]
    fn normalizes_locale_code() {
        assert_eq!(normalize_locale_code(" EN_us "), Some("en-US".to_string()));
        assert_eq!(
            normalize_locale_code(" zh_hant_tw "),
            Some("zh-Hant-TW".to_string())
        );
        assert_eq!(normalize_locale_code("und"), None);
        assert_eq!(normalize_locale_code(""), None);
    }
}
