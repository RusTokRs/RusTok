/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

#[cfg(feature = "csr")]
fn main() {
    use leptos::prelude::*;
    use rustok_auth_ui::ui::leptos::AuthProvider;
    use rustok_storefront::app::{StorefrontModulePage, StorefrontShell};
    use rustok_storefront::shared::api::configured_tenant_slug;
    use rustok_storefront::shared::context::enabled_modules::{
        ModulePolicyReadError, invalidate_pending_projection,
    };

    console_error_panic_hook::set_once();
    invalidate_pending_projection();

    let (locale, route_segment, query_params) = browser_route_context();
    let query_params = match query_params {
        Ok(params) => params,
        Err(_) => {
            let (title, description) =
                rustok_storefront::shared::local::invalid_query_strings(&locale);
            mount_to_body(move || view! {
                <main role="alert" class="container-app px-4 py-16">
                    <h1 class="text-3xl font-bold">{title.clone()}</h1>
                    <p class="mt-3 text-muted-foreground">{description.clone()}</p>
                </main>
            });
            return;
        }
    };
    let Some(tenant_slug) = configured_tenant_slug() else {
        mount_to_body(move || view! { <ModulePolicyReadError locale=locale.clone() /> });
        return;
    };
    let debug_modules = resolve_csr_debug_modules(&query_params);
    let fetch_initial = debug_modules.is_none();
    let enabled_modules = debug_modules.unwrap_or_default();

    mount_to_body(move || {
        view! {
            <AuthProvider tenant_slug=tenant_slug.clone()>
                {if let Some(route_segment) = route_segment.clone() {
                    view! {
                        <StorefrontModulePage
                            locale=locale.clone()
                            enabled_modules=enabled_modules.clone()
                            fetch_initial=fetch_initial
                            route_segment=route_segment
                            query_params=query_params.clone()
                        />
                    }
                    .into_any()
                } else {
                    view! {
                        <StorefrontShell
                            locale=locale.clone()
                            enabled_modules=enabled_modules.clone()
                            fetch_initial=fetch_initial
                            query_params=query_params.clone()
                        />
                    }
                    .into_any()
                }}
            </AuthProvider>
        }
    });
}

#[cfg(feature = "csr")]
fn browser_route_context() -> (
    String,
    Option<String>,
    Result<std::collections::HashMap<String, String>, &'static str>,
) {
    // INVARIANT: web_sys::window() is guaranteed in CSR browser runtime
    let location = web_sys::window()
        .expect("window is available in the storefront CSR runtime")
        .location();
    let pathname = location.pathname().unwrap_or_else(|_| "/".to_string());
    let search = location.search().unwrap_or_default();
    let query_params = parse_query_params(search.as_str());
    let segments = pathname
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let locale = segments
        .first()
        .filter(|segment| looks_like_locale(segment))
        .copied()
        .unwrap_or("en")
        .to_string();
    let route_offset = usize::from(
        segments
            .first()
            .is_some_and(|segment| looks_like_locale(segment)),
    );
    let route_segment = match segments.as_slice().get(route_offset..route_offset + 2) {
        Some(["modules", segment]) => Some((*segment).to_string()),
        _ => None,
    };

    (locale, route_segment, query_params)
}

#[cfg(feature = "csr")]
fn parse_query_params(
    search: &str,
) -> Result<std::collections::HashMap<String, String>, &'static str> {
    rustok_ui_core::decode_single_value_ui_query(search.strip_prefix('?').unwrap_or(search))
        .map(|values| values.into_iter().collect())
}

#[cfg(feature = "csr")]
fn looks_like_locale(segment: &str) -> bool {
    let len = segment.len();
    (len == 2 || len == 5)
        && segment
            .chars()
            .all(|ch| ch.is_ascii_alphabetic() || ch == '-')
}

// A module-list meta tag is not bound to a tenant. Standalone CSR must read
// the policy for its configured tenant rather than trusting such a bootstrap.
#[cfg(feature = "csr")]
fn resolve_csr_debug_modules(
    _query_params: &std::collections::HashMap<String, String>,
) -> Option<Vec<String>> {
    #[cfg(debug_assertions)]
    if _query_params
        .get("rustok_debug_modules")
        .map(|v| v.as_str())
        == Some("true")
    {
        return Some(vec![
            "content".into(),
            "cart".into(),
            "customer".into(),
            "product".into(),
            "taxonomy".into(),
            "region".into(),
            "pricing".into(),
            "inventory".into(),
            "order".into(),
            "payment".into(),
            "fulfillment".into(),
            "commerce".into(),
            "pages".into(),
            "blog".into(),
            "forum".into(),
            "search".into(),
        ]);
    }

    // Missing bootstrap is pending, not an authoritative empty projection.
    None
}

#[cfg(all(test, feature = "csr"))]
mod csr_query_parity_tests {
    use super::{parse_query_params, resolve_csr_debug_modules};

    #[test]
    fn standalone_csr_requires_a_policy_read_unless_explicit_debug_is_enabled() {
        assert!(resolve_csr_debug_modules(&Default::default()).is_none());
        #[cfg(debug_assertions)]
        assert!(
            resolve_csr_debug_modules(&std::collections::HashMap::from([(
                "rustok_debug_modules".to_string(),
                "true".to_string()
            )]))
            .is_some()
        );
    }

    #[test]
    fn rejects_ambiguous_and_unbounded_queries_without_repairing_selectors() {
        assert!(parse_query_params("?quantity=1&quantity=2").is_err());
        assert!(parse_query_params("?quantity=1&%71uantity=2").is_err());
        assert!(parse_query_params(&format!("?q={}", "x".repeat(16 * 1024))).is_err());
        let too_many = (0..257)
            .map(|index| format!("k{index}=1"))
            .collect::<Vec<_>>()
            .join("&");
        assert!(parse_query_params(&too_many).is_err());
        let values = parse_query_params("?quantity=&?campaign=live").unwrap();
        assert_eq!(values.get("quantity").map(String::as_str), Some(""));
        assert_eq!(values.get("?campaign").map(String::as_str), Some("live"));
    }

    #[test]
    fn decodes_unicode_and_form_encoded_query_values() {
        let query =
            parse_query_params("?tag=%D0%BD%D0%BE%D0%B2%D0%BE%D1%81%D1%82%D0%B8&q=hello+world")
                .unwrap();
        assert_eq!(query.get("tag").map(String::as_str), Some("новости"));
        assert_eq!(query.get("q").map(String::as_str), Some("hello world"));
    }
}
