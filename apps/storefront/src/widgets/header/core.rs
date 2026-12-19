#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SearchScope {
    Catalog,
    Forum,
    Blog,
    All,
}

impl SearchScope {
    pub const ALL_SCOPES: [SearchScope; 4] = [
        SearchScope::Catalog,
        SearchScope::Forum,
        SearchScope::Blog,
        SearchScope::All,
    ];

    pub fn source_module(&self) -> Option<&'static str> {
        match self {
            Self::Catalog => Some("product"),
            Self::Forum => Some("forum"),
            Self::Blog => Some("blog"),
            Self::All => None,
        }
    }

    pub fn label_key(&self) -> &'static str {
        match self {
            Self::Catalog => "header.search.catalog",
            Self::Forum => "header.search.forum",
            Self::Blog => "header.search.blog",
            Self::All => "header.search.all",
        }
    }
}

pub(super) fn resolve_default_scope(route_segment: Option<&str>) -> SearchScope {
    match route_segment.map(str::trim).filter(|s| !s.is_empty()) {
        Some("forum") => SearchScope::Forum,
        Some("blog") => SearchScope::Blog,
        Some("products") | Some("catalog") | None => SearchScope::Catalog,
        _ => SearchScope::All,
    }
}

pub(super) fn available_search_scopes(
    enabled: &std::collections::HashSet<String>,
) -> Vec<SearchScope> {
    SearchScope::ALL_SCOPES
        .into_iter()
        .filter(|scope| {
            scope
                .source_module()
                .is_none_or(|slug| enabled.contains(slug))
        })
        .collect()
}

pub(super) fn admitted_default_scope(
    route_segment: Option<&str>,
    scopes: &[SearchScope],
) -> SearchScope {
    let preferred = resolve_default_scope(route_segment);
    if scopes.contains(&preferred) {
        preferred
    } else {
        SearchScope::All
    }
}

pub(super) fn build_header_links(locale: &str) -> (String, String) {
    let locale = rustok_ui_i18n::normalize_locale_tag(locale).unwrap_or_else(|| "en".to_string());
    let context = rustok_ui_core::UiRouteContext {
        locale: Some(locale.clone()),
        ..Default::default()
    };
    (format!("/{locale}"), context.module_route_base("search"))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LanguageLink {
    pub locale: String,
    pub label: String,
    pub href: String,
}

pub(super) fn build_language_links<'a>(
    enabled: impl IntoIterator<Item = &'a str>,
) -> Vec<LanguageLink> {
    let mut seen = std::collections::HashSet::new();
    let links: Vec<_> = enabled
        .into_iter()
        .filter_map(rustok_ui_i18n::normalize_locale_tag)
        .filter(|locale| seen.insert(locale.clone()))
        .map(|locale| {
            let label = match locale.as_str() {
                "en" => "English",
                "ru" => "Русский",
                "fr" => "Français",
                other => other,
            };
            LanguageLink {
                label: label.to_owned(),
                href: storefront_root_for_locale(&locale),
                locale,
            }
        })
        .collect();
    if links.len() > 1 { links } else { Vec::new() }
}

pub(super) fn storefront_root_for_locale(locale: &str) -> String {
    build_header_links(locale).0
}

#[cfg(test)]
mod tests {
    use super::{
        SearchScope, admitted_default_scope, available_search_scopes, build_header_links,
        build_language_links, resolve_default_scope, storefront_root_for_locale,
    };

    #[test]
    fn header_language_links_follow_the_site_enabled_list() {
        assert_eq!(storefront_root_for_locale(" RU "), "/ru");
        assert_eq!(storefront_root_for_locale("fr_CA"), "/fr-CA");

        let links = build_language_links(["en", "ru", "fr"]);
        assert_eq!(
            links
                .iter()
                .map(|link| link.href.as_str())
                .collect::<Vec<_>>(),
            ["/en", "/ru", "/fr"]
        );
        assert_eq!(links[2].label, "Français");
        assert!(
            build_language_links(["en", "ru"])
                .iter()
                .all(|link| link.locale != "fr")
        );
        assert!(build_language_links([]).is_empty());
        assert!(build_language_links(["en"]).is_empty());
        assert!(build_language_links(["fr", " FR ", "***"]).is_empty());
        assert_eq!(build_language_links(["fr", "en", " FR "]).len(), 2);
    }

    #[test]
    fn resolve_default_scope_identifies_module_contexts() {
        assert_eq!(resolve_default_scope(None), SearchScope::Catalog);
        assert_eq!(resolve_default_scope(Some("")), SearchScope::Catalog);
        assert_eq!(resolve_default_scope(Some("forum")), SearchScope::Forum);
        assert_eq!(resolve_default_scope(Some("  forum  ")), SearchScope::Forum);
        assert_eq!(resolve_default_scope(Some("blog")), SearchScope::Blog);
        assert_eq!(resolve_default_scope(Some("search")), SearchScope::All);
        assert_eq!(resolve_default_scope(Some("custom")), SearchScope::All);
    }

    #[test]
    fn header_search_uses_mounted_route_and_canonical_locale() {
        assert_eq!(build_header_links("fr_CA").1, "/fr-CA/modules/search");
        assert_eq!(build_header_links("ru").1, "/ru/modules/search");
        assert_eq!(build_header_links("../").1, "/en/modules/search");
    }

    #[test]
    fn search_scopes_exclude_disabled_modules() {
        use std::collections::HashSet;
        assert_eq!(available_search_scopes(&HashSet::new()), [SearchScope::All]);
        let enabled = HashSet::from(["forum".to_string(), "blog".to_string()]);
        let scopes = available_search_scopes(&enabled);
        assert_eq!(
            scopes,
            [SearchScope::Forum, SearchScope::Blog, SearchScope::All]
        );
        assert_eq!(admitted_default_scope(None, &scopes), SearchScope::All);
        assert_eq!(
            admitted_default_scope(Some("forum"), &scopes),
            SearchScope::Forum
        );
        assert_eq!(
            admitted_default_scope(Some("products"), &scopes),
            SearchScope::All
        );
    }
}
