use std::collections::{BTreeMap, HashSet};

use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_location, use_navigate, use_query_map};
use leptos_ui_routing::{RouteLocale, RouteQueryPolicy};
use rustok_ui_core::{UiEnabledModules, UiRouteContext, sanitize_admin_route_query};

use crate::{Locale, use_admin_locale};

#[component]
pub fn ModuleRequestProvider(
    route_segment: Option<String>,
    subpath: Option<String>,
    enabled_modules: HashSet<String>,
    children: Children,
) -> impl IntoView {
    let query_map = use_query_map();
    let location = use_location();
    let navigate = use_navigate();
    let raw_query = Signal::derive(move || {
        query_map
            .get()
            .latest_values()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>()
    });
    let route_segment_for_sanitize = route_segment.clone();
    let subpath_for_sanitize = subpath.clone();
    let sanitized_query = Signal::derive(move || {
        sanitize_admin_route_query(
            route_segment_for_sanitize.as_deref(),
            subpath_for_sanitize.as_deref(),
            &raw_query.get(),
        )
    });
    let i18n = use_admin_locale();
    let reactive_locale = Signal::derive(move || match i18n.current() {
        Locale::En => Some("en".to_string()),
        Locale::Ru => Some("ru".to_string()),
    });

    leptos::logging::log!(
        "ModuleRequestProvider init: route_segment={:?}, subpath={:?}",
        route_segment,
        subpath
    );
    Effect::new(move |_| {
        let raw_query = raw_query.get();
        let sanitized_query = sanitized_query.get();
        leptos::logging::log!(
            "ModuleRequestProvider Effect: raw={:?}, sanitized={:?}",
            raw_query,
            sanitized_query
        );
        if raw_query == sanitized_query {
            return;
        }

        let pathname = location.pathname.get();
        let href = if sanitized_query.is_empty() {
            pathname
        } else {
            let query = serde_urlencoded::to_string(sanitized_query).unwrap_or_default();
            format!("{pathname}?{query}")
        };
        leptos::logging::log!("ModuleRequestProvider navigating to href={}", href);
        navigate(
            &href,
            NavigateOptions {
                replace: true,
                resolve: false,
                ..NavigateOptions::default()
            },
        );
    });

    provide_context(RouteLocale(reactive_locale));
    provide_context(RouteQueryPolicy::new(sanitize_admin_route_query));
    provide_context(UiEnabledModules(enabled_modules));
    provide_context(UiRouteContext {
        locale: reactive_locale.get_untracked(),
        route_segment,
        subpath,
        query: sanitized_query.get_untracked(),
    });

    children()
}
