use rustok_ui_core::{UiRouteQueryIntent, normalize_ui_text};

pub const DEFAULT_POST_SLUG: &str = "latest";
pub const DEFAULT_ROUTE_SEGMENT: &str = "blog";
pub const SELECTED_POST_QUERY_KEY: &str = "slug";
pub const POSTS_CURSOR_QUERY_KEY: &str = "postsCursor";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlogStorefrontRouteState {
    pub selected_slug: String,
    pub selected_slug_query_key: &'static str,
    pub route_segment: String,
    pub tag: Option<String>,
    pub category_id: Option<String>,
}

impl BlogStorefrontRouteState {
    pub fn with_filters(mut self, tag: Option<String>, category_id: Option<String>) -> Self {
        self.tag = tag.as_deref().and_then(normalize_ui_text);
        self.category_id = category_id.as_deref().and_then(normalize_ui_text);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlogStorefrontFetchRequest {
    pub post_slug: String,
    pub locale: Option<String>,
    pub tag: Option<String>,
    pub category_id: Option<String>,
    /// Opaque keyset cursor (`next_cursor` of the previous posts page).
    pub posts_after: Option<String>,
}

pub fn build_storefront_route_state(
    route_slug: Option<String>,
    route_segment: Option<String>,
) -> BlogStorefrontRouteState {
    BlogStorefrontRouteState {
        selected_slug: selected_slug_or_default(route_slug, DEFAULT_POST_SLUG),
        selected_slug_query_key: SELECTED_POST_QUERY_KEY,
        route_segment: route_segment_or_default(route_segment, DEFAULT_ROUTE_SEGMENT),
        tag: None,
        category_id: None,
    }
}

pub fn build_storefront_fetch_request(
    route_state: &BlogStorefrontRouteState,
    locale: Option<String>,
) -> BlogStorefrontFetchRequest {
    BlogStorefrontFetchRequest {
        post_slug: selected_slug_or_default(
            Some(route_state.selected_slug.clone()),
            DEFAULT_POST_SLUG,
        ),
        locale: locale.as_deref().and_then(normalize_ui_text),
        tag: route_state.tag.clone(),
        category_id: route_state.category_id.clone(),
        posts_after: None,
    }
}

pub fn selected_slug_or_default(value: Option<String>, default_slug: &str) -> String {
    value
        .as_deref()
        .and_then(normalize_ui_text)
        .unwrap_or_else(|| default_slug.to_string())
}

/// Replaces a retired selected-post query slug with the canonical slug returned
/// by the Blog owner. An absent query is the default listing route, not a redirect.
pub fn canonical_selected_post_slug_intent(
    requested_slug: Option<&str>,
    canonical_slug: Option<&str>,
) -> Option<UiRouteQueryIntent> {
    let requested_slug = requested_slug.filter(|value| !value.trim().is_empty())?;
    // "latest" is the virtual default route, not a retired post slug.
    if requested_slug == DEFAULT_POST_SLUG {
        return None;
    }
    let canonical_slug = canonical_slug.filter(|value| !value.trim().is_empty())?;
    (requested_slug != canonical_slug)
        .then(|| UiRouteQueryIntent::replace(SELECTED_POST_QUERY_KEY, canonical_slug.to_string()))
}

pub fn route_segment_or_default(value: Option<String>, default_segment: &str) -> String {
    value
        .as_deref()
        .and_then(normalize_ui_text)
        .unwrap_or_else(|| default_segment.to_string())
}

pub fn module_href(base: &str, slug: &str) -> String {
    format!("{base}?slug={slug}")
}

pub fn open_link_label(label: &str, slug: &str) -> String {
    format!("{label} {slug}")
}

pub struct PostLinkView {
    pub href: String,
    pub open_label: String,
}

pub fn post_link(base: &str, slug: &str, open_label: &str) -> (String, String) {
    (
        module_href(base, slug),
        self::open_link_label(open_label, slug),
    )
}

pub fn post_link_typed_view(base: &str, slug: &str, open_label: &str) -> PostLinkView {
    let (href, open_label) = post_link(base, slug, open_label);
    PostLinkView { href, open_label }
}

/// Builds the RSS feed link for a locale. The RSS route is mounted by the
/// Leptos host, not by the generic module page.
pub fn feed_href(locale: Option<&str>) -> String {
    match locale.map(str::trim).filter(|value| !value.is_empty()) {
        Some(locale) => format!("/{locale}/blog/feed.xml"),
        None => "/blog/feed.xml".to_string(),
    }
}

/// Builds a filter link that preserves the selected post and other active
/// filters while changing one filter. Cursor state is deliberately excluded:
/// a cursor belongs to the old filter set.
pub fn filter_query_href(
    slug: Option<&str>,
    tag: Option<&str>,
    category: Option<&str>,
    search: Option<&str>,
) -> String {
    let mut pairs = Vec::new();
    for (key, value) in [
        ("slug", slug),
        ("tag", tag),
        ("category", category),
        ("q", search),
    ] {
        if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
            pairs.push(format!("{key}={}", percent_encode(value)));
        }
    }
    format!("?{}", pairs.join("&"))
}

/// Opens the archive instead of the editorial home on the same localized route.
pub fn archive_href(index: &str) -> String {
    format!("{index}?view=archive")
}

pub fn category_href(index: &str, id: &str) -> String {
    format!("{index}?view=archive&category={}", percent_encode(id))
}

pub fn tag_href(index: &str, slug: &str) -> String {
    format!("{index}?view=archive&tag={}", percent_encode(slug))
}

pub fn percent_encode(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                result.push(b as char);
            }
            _ => {
                result.push_str(&format!("%{:02X}", b));
            }
        }
    }
    result
}

#[cfg(test)]
mod canonical_slug_tests {
    use super::canonical_selected_post_slug_intent;

    #[test]
    fn only_a_resolved_retired_slug_produces_a_replace_intent() {
        assert!(canonical_selected_post_slug_intent(Some("retired"), Some("current")).is_some());
        assert!(canonical_selected_post_slug_intent(Some("latest"), Some("current")).is_none());
        assert!(canonical_selected_post_slug_intent(Some("current"), Some("current")).is_none());
        assert!(canonical_selected_post_slug_intent(None, Some("current")).is_none());
        assert!(canonical_selected_post_slug_intent(Some("retired"), None).is_none());
    }
}

#[cfg(test)]
mod archive_link_tests {
    use super::{archive_href, category_href, tag_href};

    #[test]
    fn tag_filter_preserves_the_localized_archive_and_encodes_the_slug() {
        assert_eq!(
            tag_href("/ru/stati", "rust-2026"),
            "/ru/stati?view=archive&tag=rust-2026",
        );
        assert_eq!(tag_href("/blog", "a&b"), "/blog?view=archive&tag=a%26b");
    }

    #[test]
    fn archive_link_bypasses_the_editorial_home_on_a_localized_route() {
        assert_eq!(archive_href("/ru/stati"), "/ru/stati?view=archive");
        assert_eq!(archive_href("/articles"), "/articles?view=archive");
    }

    #[test]
    fn category_link_preserves_the_localized_archive() {
        assert_eq!(
            category_href("/ru/stati", "00000000-0000-4000-8000-000000000003"),
            "/ru/stati?view=archive&category=00000000-0000-4000-8000-000000000003",
        );
    }
}
