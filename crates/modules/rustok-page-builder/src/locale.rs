//! Native request locale negotiation using the shared platform parser.
use rustok_page_builder_ports::locale::PageBuilderLocaleContext;
use rustok_ui_i18n::{accept_language_catalog_locales, normalize_locale_tag};

pub fn locale_context_from_request(
    route_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
    accept_language: Option<&str>,
    configured_fallbacks: &[String],
) -> PageBuilderLocaleContext {
    let accepted = accept_language
        .map(accept_language_catalog_locales)
        .unwrap_or_default();
    let locale = route_locale
        .and_then(normalize_locale_tag)
        .or_else(|| accepted.first().cloned())
        .or_else(|| tenant_default_locale.and_then(normalize_locale_tag));
    let fallback_locales = accepted
        .into_iter()
        // `skip_while` stopped at the first non-matching candidate, so it
        // only ever removed a leading duplicate; `PageBuilderLocaleContext::new` did the real
        // de-duplication. Filter expresses the intent without pretending.
        .filter(|candidate| locale.as_deref() != Some(candidate.as_str()))
        .chain(tenant_default_locale.and_then(normalize_locale_tag))
        .chain(
            configured_fallbacks
                .iter()
                .filter_map(|value| normalize_locale_tag(value)),
        )
        .collect::<Vec<_>>();
    PageBuilderLocaleContext::new(locale.as_deref(), fallback_locales)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_context_uses_shared_quality_sorted_accept_language_parser() {
        let context = locale_context_from_request(
            None,
            None,
            Some("en-US;q=0.7, ru-RU, de;q=0.7, *;q=0.9, fr;q=0"),
            &[],
        );

        assert_eq!(context.locale.as_deref(), Some("ru-RU"));
        assert_eq!(context.fallback_locales, vec!["en-US", "de"]);
    }

    #[test]
    fn request_locale_prefers_route_then_header_then_tenant_default() {
        let configured = vec!["en".to_string(), "de-DE".to_string()];
        let route = locale_context_from_request(
            Some("ru_RU"),
            Some("en"),
            Some("fr, de;q=0.8"),
            &configured,
        );
        assert_eq!(route.locale.as_deref(), Some("ru-RU"));
        assert_eq!(route.fallback_locales, vec!["fr", "de", "en", "de-DE"]);

        let header =
            locale_context_from_request(None, Some("en"), Some("fr, de;q=0.8"), &configured);
        assert_eq!(header.locale.as_deref(), Some("fr"));
        assert_eq!(header.fallback_locales, vec!["de", "en", "de-DE"]);
    }

    #[test]
    fn applying_locale_preserves_business_context() {
        let locale = PageBuilderLocaleContext::new(Some("ru-RU"), ["ru", "en"]);
        let context = locale.apply_to_context(&json!({
            "customer": { "name": "Ada" },
            "$locale": "de"
        }));
        assert_eq!(context["$locale"], "ru-RU");
        assert_eq!(context["$fallback_locales"], json!(["ru", "en"]));
        assert_eq!(context["customer"]["name"], "Ada");
    }

    #[test]
    fn invalid_and_duplicate_fallbacks_are_removed() {
        let locale =
            PageBuilderLocaleContext::new(Some("ru"), ["ru", "invalid locale", "en", "EN"]);
        assert_eq!(locale.fallback_locales, vec!["en"]);
    }
}
