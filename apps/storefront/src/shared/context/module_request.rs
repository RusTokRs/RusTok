use std::collections::{BTreeMap, HashMap};

use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;

#[component]
pub fn ModuleRequestProvider(
    locale: Option<String>,
    route_segment: Option<String>,
    subpath: Option<String>,
    query_params: HashMap<String, String>,
    children: Children,
) -> impl IntoView {
    let query = query_params.into_iter().collect::<BTreeMap<_, _>>();
    #[cfg(feature = "ssr")]
    let hide_storefront_locale_prefix = crate::locale_urls::bare_navigation();
    #[cfg(not(feature = "ssr"))]
    let hide_storefront_locale_prefix = false;
    provide_context(UiRouteContext {
        hide_storefront_locale_prefix,
        locale,
        route_segment,
        subpath,
        query,
    });
    children()
}
