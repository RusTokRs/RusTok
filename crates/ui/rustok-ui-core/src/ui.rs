use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UiRouteContext {
    pub locale: Option<String>,
    /// Shopper link presentation only; does not change the content locale.
    #[serde(default)]
    pub hide_storefront_locale_prefix: bool,
    pub route_segment: Option<String>,
    pub subpath: Option<String>,
    pub query: BTreeMap<String, String>,
}

/// Tenant-effective module slugs provided by the current UI host for page composition.
/// Owner endpoints still authorize each operation.
#[derive(Clone, Debug)]
pub struct UiEnabledModules(pub HashSet<String>);

/// Per-response Content Security Policy nonce that a host hands to module surfaces.
///
/// A host that enforces `script-src` / `style-src` with a nonce provides this value as render
/// context. A module that has to render an inline `<script>` or `<style>` element reads it and
/// writes it into the element's `nonce` attribute; the browser drops the element otherwise.
///
/// The value is limited to the CSP `base64-value` alphabet, so it can be written into an HTML
/// attribute as is. Any other value is rejected instead of escaped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiCspNonce(String);

impl UiCspNonce {
    pub fn new(value: &str) -> Option<Self> {
        let value = value.trim();
        let is_nonce_byte =
            |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_');
        let body = value.trim_end_matches('=');
        let valid = !body.is_empty() && body.bytes().all(is_nonce_byte);
        valid.then(|| Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiRouteQueryUpdate {
    Clear,
    Replace(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiRouteQueryIntent {
    Push { key: &'static str, value: String },
    Replace { key: &'static str, value: String },
    Clear { key: &'static str },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiRouteQueryWrite {
    pub updates: Vec<(&'static str, Option<String>)>,
    pub replace: bool,
}

impl UiRouteQueryUpdate {
    pub fn into_query_value(self) -> Option<String> {
        match self {
            Self::Clear => None,
            Self::Replace(value) => Some(value),
        }
    }
}

impl UiRouteQueryIntent {
    pub fn push(key: &'static str, value: impl Into<String>) -> Self {
        Self::Push {
            key,
            value: value.into(),
        }
    }

    pub fn replace(key: &'static str, value: impl Into<String>) -> Self {
        Self::Replace {
            key,
            value: value.into(),
        }
    }

    pub fn clear(key: &'static str) -> Self {
        Self::Clear { key }
    }

    pub fn into_write(self) -> UiRouteQueryWrite {
        match self {
            Self::Push { key, value } => UiRouteQueryWrite {
                updates: vec![(key, Some(value))],
                replace: false,
            },
            Self::Replace { key, value } => UiRouteQueryWrite {
                updates: vec![(key, Some(value))],
                replace: true,
            },
            Self::Clear { key } => UiRouteQueryWrite {
                updates: vec![(key, None)],
                replace: true,
            },
        }
    }
}

pub fn normalize_ui_text(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn normalize_optional_ui_text(value: Option<String>) -> Option<String> {
    value.and_then(|value| normalize_ui_text(value.as_str()))
}

pub fn normalize_required_ui_text(value: String) -> String {
    value.trim().to_string()
}

pub fn parse_ui_csv(value: &str) -> Vec<String> {
    value.split(',').filter_map(normalize_ui_text).collect()
}

pub fn route_query_update_for_text(value: &str) -> UiRouteQueryUpdate {
    if value.trim().is_empty() {
        UiRouteQueryUpdate::Clear
    } else {
        UiRouteQueryUpdate::Replace(value.to_string())
    }
}

pub fn ui_busy_key(action: &str) -> String {
    action.trim().to_string()
}

pub fn ui_busy_key_with_id(action: &str, item_id: &str) -> String {
    format!("{}:{}", action.trim(), item_id.trim())
}

pub fn ui_optional_busy_key_with_id(action: &str, item_id: Option<&str>) -> String {
    match item_id.and_then(normalize_ui_text) {
        Some(item_id) => ui_busy_key_with_id(action, item_id.as_str()),
        None => ui_busy_key(action),
    }
}

pub fn ui_busy_key_matches_action(busy_key: Option<&str>, action: &str) -> bool {
    let action = action.trim();
    let prefix = format!("{action}:");
    busy_key
        .map(|key| key == action || key.starts_with(prefix.as_str()))
        .unwrap_or(false)
}

pub fn ui_busy_key_last_segment_matches(busy_key: Option<&str>, item_id: &str) -> bool {
    let Some(item_id) = normalize_ui_text(item_id) else {
        return false;
    };

    busy_key
        .and_then(|value| value.rsplit(':').next())
        .map(|busy_item_id| busy_item_id == item_id)
        .unwrap_or(false)
}

pub fn ui_scoped_busy_key(scope: &str, action: &str, item_id: Option<&str>) -> String {
    let scope = scope.trim();
    let action = action.trim();
    match item_id.and_then(normalize_ui_text) {
        Some(item_id) => format!("{scope}:{action}:{item_id}"),
        None => format!("{scope}:{action}"),
    }
}

impl UiRouteContext {
    pub fn query_value(&self, key: &str) -> Option<&str> {
        self.query.get(key).map(String::as_str)
    }

    pub fn admin_module_route_base(&self, route_segment: &str) -> String {
        let route_segment = route_segment.trim_matches('/');
        if route_segment.is_empty() {
            "/modules".to_string()
        } else {
            format!("/modules/{route_segment}")
        }
    }

    pub fn storefront_home_path(&self) -> String {
        if self.hide_storefront_locale_prefix {
            return "/".to_owned();
        }
        self.locale
            .as_deref()
            .map_or_else(|| "/".to_owned(), |locale| format!("/{locale}"))
    }

    pub fn module_route_base(&self, route_segment: &str) -> String {
        if self.hide_storefront_locale_prefix {
            return self.admin_module_route_base(route_segment);
        }
        self.canonical_module_route_base(route_segment)
    }

    /// Portable link and canonical URL use the explicit locale when present.
    pub fn canonical_module_route_base(&self, route_segment: &str) -> String {
        let route_segment = route_segment.trim_matches('/');
        match self
            .locale
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(locale) if route_segment.is_empty() => format!("/{locale}/modules"),
            Some(locale) => format!("/{locale}/modules/{route_segment}"),
            None if route_segment.is_empty() => "/modules".to_string(),
            None => format!("/modules/{route_segment}"),
        }
    }

    pub fn subpath(&self) -> Option<&str> {
        self.subpath.as_deref()
    }

    pub fn subpath_matches(&self, prefix: &str) -> bool {
        self.subpath()
            .map(|subpath| subpath == prefix || subpath.starts_with(&format!("{prefix}/")))
            .unwrap_or(false)
    }
}

pub fn safe_join_url(base: &str, path: &str) -> String {
    let clean_path = path.trim_start_matches('/');
    if let Ok(mut base_url) = url::Url::parse(base) {
        let current_path = base_url.path().trim_end_matches('/');
        let new_path = if current_path.is_empty() {
            format!("/{clean_path}")
        } else {
            format!("{current_path}/{clean_path}")
        };
        base_url.set_path(&new_path);
        return base_url.to_string();
    }
    format!("{}/{}", base.trim_end_matches('/'), clean_path)
}

/// Decode the host's single-valued query contract without erasing duplicates or explicit blanks.
pub fn decode_single_value_ui_query(query: &str) -> Result<BTreeMap<String, String>, &'static str> {
    if query.len() > 16 * 1024 {
        return Err("query_too_large");
    }
    let mut values = BTreeMap::new();
    for (index, (key, value)) in url::form_urlencoded::parse(query.as_bytes()).enumerate() {
        if index >= 256
            || values
                .insert(key.into_owned(), value.into_owned())
                .is_some()
        {
            return Err("query_duplicate_or_too_many_pairs");
        }
    }
    Ok(values)
}

/// Encode already-admitted values without dropping explicit empty values. Strict route selectors
/// need `quantity=` to remain invalid across reloads rather than becoming default quantity one.
pub fn encode_ui_query_pairs(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs.iter().copied())
        .finish()
}

/// Applies `key=value` pairs on top of a UI route path that may already carry a query string.
///
/// `Some(value)` replaces every existing occurrence of the key, `None` removes it, and an empty
/// value clears it as well — a cleared last key drops the query string entirely, so the returned
/// path stays canonical for links, form actions and redirect targets. Keys and values are
/// percent-encoded with the same rules a browser form uses, so a value may safely contain `=`,
/// `;`, `&` or spaces. A path that cannot be split is returned unchanged.
///
/// ```ignore
/// let href = apply_ui_query_pairs("/products", &[("attribute_filters", Some("color=red;size=m".into()))]);
/// assert_eq!(href, "/products?attribute_filters=color%3Dred%3Bsize%3Dm");
/// ```
pub fn apply_ui_query_pairs(base: &str, pairs: &[(&str, Option<String>)]) -> String {
    // A fragment belongs to the URL, never to the last query value: without this cut
    // `/products?color=red#reviews` filters on `red#reviews` and the anchor is lost on the way out.
    // The TypeScript mirror (`packages/rustok-ui-grid/src/url.ts`) splits it the same way.
    let (target, fragment) = match base.find('#') {
        Some(index) => base.split_at(index),
        None => (base, ""),
    };
    let (path, query) = target
        .split_once('?')
        .map_or((target, ""), |(path, query)| (path, query));
    let mut merged: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    for (key, value) in pairs {
        let next_value = value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let existing_index = merged
            .iter()
            .position(|(existing_key, _)| existing_key.as_str() == *key);
        match (existing_index, next_value) {
            // Keep the first occurrence in place and discard stale duplicates so one key has one
            // canonical value after every update.
            (Some(index), Some(value)) => {
                merged[index].1 = value.to_string();
                let mut kept_existing = false;
                merged.retain(|(existing_key, _)| {
                    if existing_key.as_str() == *key {
                        if kept_existing {
                            false
                        } else {
                            kept_existing = true;
                            true
                        }
                    } else {
                        true
                    }
                });
            }
            (Some(_), None) => merged.retain(|(existing_key, _)| existing_key.as_str() != *key),
            (None, Some(value)) => merged.push(((*key).to_string(), value.to_string())),
            (None, None) => {}
        }
    }
    if merged.is_empty() {
        return format!("{path}{fragment}");
    }
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in &merged {
        serializer.append_pair(key, value);
    }
    format!("{path}?{}{fragment}", serializer.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_query_pairs_replace_remove_and_encode_route_values() {
        // A fragment survives the rewrite and never leaks into the value beside it.
        assert_eq!(
            apply_ui_query_pairs(
                "/products?search=bag#reviews",
                &[("search", Some("shoe".into()))]
            ),
            "/products?search=shoe#reviews"
        );
        assert_eq!(
            apply_ui_query_pairs("/products?search=bag#reviews", &[("search", None)]),
            "/products#reviews"
        );
        assert_eq!(
            apply_ui_query_pairs("/products#reviews", &[("sort_by", Some("price".into()))]),
            "/products?sort_by=price#reviews"
        );

        let href = apply_ui_query_pairs(
            "/products?search=bag&attribute_filters=color%3Dred",
            &[("attribute_filters", Some("color=red;size=m".to_string()))],
        );
        assert_eq!(
            href,
            "/products?search=bag&attribute_filters=color%3Dred%3Bsize%3Dm"
        );
    }

    #[test]
    fn ui_query_pairs_drop_empty_keys_and_empty_query_strings() {
        assert_eq!(
            apply_ui_query_pairs("/products?search=bag", &[("search", None)]),
            "/products"
        );
        assert_eq!(
            apply_ui_query_pairs(
                "/products?search=bag",
                &[("search", Some("   ".to_string()))]
            ),
            "/products"
        );
    }

    #[test]
    fn ui_query_pairs_keep_untouched_keys_and_repeat_free_values() {
        let href = apply_ui_query_pairs(
            "/products?search=bag&sort=desc",
            &[
                ("search", Some("bag".to_string())),
                ("page", Some("2".to_string())),
            ],
        );
        assert_eq!(href, "/products?search=bag&sort=desc&page=2");
    }

    #[test]
    fn ui_query_pairs_replace_or_remove_every_duplicate_key() {
        assert_eq!(
            apply_ui_query_pairs(
                "/products?tag=red&search=bag&tag=blue",
                &[("tag", Some("green".to_string()))],
            ),
            "/products?tag=green&search=bag"
        );
        assert_eq!(
            apply_ui_query_pairs("/products?tag=red&search=bag&tag=blue", &[("tag", None)],),
            "/products?search=bag"
        );
    }

    #[test]
    fn ui_query_pairs_return_the_bare_path_for_an_empty_route() {
        assert_eq!(apply_ui_query_pairs("/products", &[]), "/products");
    }

    #[test]
    fn safe_join_url_handles_trailing_and_leading_slashes() {
        assert_eq!(
            safe_join_url("https://example.com/api", "v1/users"),
            "https://example.com/api/v1/users"
        );
        assert_eq!(
            safe_join_url("https://example.com/api/", "/v1/users"),
            "https://example.com/api/v1/users"
        );
        assert_eq!(
            safe_join_url("/relative/base", "endpoint"),
            "/relative/base/endpoint"
        );
    }

    use super::{
        UiRouteContext, UiRouteQueryIntent, UiRouteQueryUpdate, normalize_optional_ui_text,
        normalize_required_ui_text, normalize_ui_text, parse_ui_csv, route_query_update_for_text,
        ui_busy_key, ui_busy_key_last_segment_matches, ui_busy_key_matches_action,
        ui_busy_key_with_id, ui_optional_busy_key_with_id, ui_scoped_busy_key,
    };

    #[test]
    fn module_route_base_uses_locale_prefix_when_present() {
        let route_context = UiRouteContext {
            locale: Some("fr".to_string()),
            ..Default::default()
        };

        assert_eq!(route_context.module_route_base("blog"), "/fr/modules/blog");
    }

    #[test]
    fn module_route_base_falls_back_to_legacy_path_without_locale() {
        let route_context = UiRouteContext::default();

        assert_eq!(route_context.module_route_base("pages"), "/modules/pages");
    }

    #[test]
    fn shared_ui_input_helpers_normalize_text_and_csv() {
        assert_eq!(
            normalize_ui_text("  catalog  "),
            Some("catalog".to_string())
        );
        assert_eq!(normalize_ui_text("   "), None);
        assert_eq!(
            parse_ui_csv(" product, blog ,, pages "),
            vec![
                "product".to_string(),
                "blog".to_string(),
                "pages".to_string()
            ]
        );
        assert_eq!(
            normalize_optional_ui_text(Some("  storefront  ".to_string())),
            Some("storefront".to_string())
        );
        assert_eq!(normalize_optional_ui_text(Some("   ".to_string())), None);
        assert_eq!(
            normalize_required_ui_text("  cart-1  ".to_string()),
            "cart-1".to_string()
        );
    }

    #[test]
    fn route_query_update_for_text_preserves_replacement_value() {
        assert_eq!(
            route_query_update_for_text("   "),
            UiRouteQueryUpdate::Clear
        );
        assert_eq!(
            route_query_update_for_text("  botas "),
            UiRouteQueryUpdate::Replace("  botas ".to_string())
        );
        assert_eq!(
            UiRouteQueryUpdate::Replace("value".to_string()).into_query_value(),
            Some("value".to_string())
        );
        assert_eq!(UiRouteQueryUpdate::Clear.into_query_value(), None);
    }

    #[test]
    fn route_query_intent_encodes_push_replace_and_clear_writes() {
        assert_eq!(
            UiRouteQueryIntent::push("product_id", "product-1").into_write(),
            super::UiRouteQueryWrite {
                updates: vec![("product_id", Some("product-1".to_string()))],
                replace: false,
            }
        );
        assert_eq!(
            UiRouteQueryIntent::replace("product_id", "product-2").into_write(),
            super::UiRouteQueryWrite {
                updates: vec![("product_id", Some("product-2".to_string()))],
                replace: true,
            }
        );
        assert_eq!(
            UiRouteQueryIntent::clear("product_id").into_write(),
            super::UiRouteQueryWrite {
                updates: vec![("product_id", None)],
                replace: true,
            }
        );
    }

    #[test]
    fn shared_busy_key_helpers_encode_common_ui_operations() {
        assert_eq!(ui_busy_key(" upload "), "upload");
        assert_eq!(ui_busy_key_with_id(" edit ", " item-1 "), "edit:item-1");
        assert_eq!(
            ui_optional_busy_key_with_id("save", Some(" item-2 ")),
            "save:item-2"
        );
        assert_eq!(ui_optional_busy_key_with_id("save", Some("   ")), "save");
        assert!(ui_busy_key_matches_action(Some("save:item-2"), "save"));
        assert!(ui_busy_key_matches_action(Some("save"), "save"));
        assert!(!ui_busy_key_matches_action(Some("publish:item-2"), "save"));
        assert!(ui_busy_key_last_segment_matches(
            Some("category:edit:item-2"),
            " item-2 "
        ));
        assert!(!ui_busy_key_last_segment_matches(
            Some("category:edit:item-20"),
            " item-2 "
        ));
        assert_eq!(
            ui_scoped_busy_key(" category ", " edit ", Some(" item-3 ")),
            "category:edit:item-3"
        );
        assert_eq!(
            ui_scoped_busy_key("category", "save", None),
            "category:save"
        );
    }
}

#[cfg(test)]
mod csp_nonce_tests {
    use super::UiCspNonce;

    #[test]
    fn accepts_the_csp_base64_value_alphabet() {
        for value in ["0f3a9c", "AbC+/-_09", "YWJj", "YWI=", "YQ==", "  0f3a9c  "] {
            let nonce = UiCspNonce::new(value).expect("valid nonce");
            assert_eq!(nonce.as_str(), value.trim());
        }
    }

    #[test]
    fn rejects_values_that_would_need_escaping_in_an_attribute() {
        for value in [
            "",
            "   ",
            "=",
            "a b",
            "a\"b",
            "a'b",
            "a>b",
            "a&b",
            "a=b",
            "\u{43d}\u{43e}\u{43d}\u{441}",
        ] {
            assert_eq!(UiCspNonce::new(value), None, "{value:?}");
        }
    }
}
