/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

#![recursion_limit = "256"]

#[cfg(all(feature = "product-buyer-island", target_arch = "wasm32"))]
mod cart_buyer_client;
#[cfg(any(test, all(feature = "product-buyer-island", target_arch = "wasm32")))]
mod cart_buyer_route;
mod enabled_module_events;

#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
pub mod app;
#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
pub mod entities;
#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
pub mod modules;
#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
pub mod pages;
#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
pub mod shared;
#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
pub mod widgets;

#[cfg(all(feature = "blog-comment-island", target_arch = "wasm32"))]
thread_local! {
    static BLOG_UNMOUNT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static BLOG_RETIRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(
    feature = "blog-comment-island",
    not(feature = "product-buyer-island"),
    target_arch = "wasm32"
))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn start_blog_comment_client() -> Result<(), wasm_bindgen::JsValue> {
    start_blog_comment_with_auth(None)
}

#[cfg(all(feature = "blog-comment-island", target_arch = "wasm32"))]
fn start_blog_comment_with_auth(
    shared: Option<(String, rustok_auth_ui::ui::leptos::AuthContext)>,
) -> Result<(), wasm_bindgen::JsValue> {
    use leptos::prelude::*;
    use wasm_bindgen::JsCast;

    if BLOG_RETIRED.with(std::cell::Cell::get) {
        return Err(wasm_bindgen::JsValue::from_str(
            "Blog discussion requires a fresh document",
        ));
    }
    if BLOG_UNMOUNT.with(|slot| slot.borrow().is_some()) {
        return Ok(());
    }
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return Ok(());
    };
    let roots = document.query_selector_all("[data-blog-comment-island='true']")?;
    if roots.length() == 0 && shared.is_none() {
        return Ok(());
    }
    if roots.length() != 1 {
        return Err(wasm_bindgen::JsValue::from_str(
            "Blog discussion mount is ambiguous",
        ));
    }
    let root = roots
        .item(0)
        .and_then(|node| node.dyn_into::<web_sys::HtmlElement>().ok())
        .ok_or_else(|| wasm_bindgen::JsValue::from_str("Blog discussion mount point is invalid"))?;
    if root.has_attribute("data-blog-comment-client-mounted") {
        return if shared.is_some() {
            Err(wasm_bindgen::JsValue::from_str(
                "Blog discussion already marked mounted",
            ))
        } else {
            Ok(())
        };
    }
    let hosts = document.query_selector_all("[data-rustok-storefront-tenant]")?;
    if hosts.length() != 1 {
        return Err(wasm_bindgen::JsValue::from_str(
            "Blog discussion tenant is ambiguous or missing",
        ));
    }
    let host = hosts
        .item(0)
        .and_then(|node| node.dyn_into::<web_sys::Element>().ok())
        .filter(|host| host.contains(Some(root.unchecked_ref::<web_sys::Node>())))
        .ok_or_else(|| wasm_bindgen::JsValue::from_str("Blog discussion host is invalid"))?;
    let tenant = host
        .get_attribute("data-rustok-storefront-tenant")
        .filter(|tenant| {
            !tenant.is_empty()
                && tenant.trim() == tenant
                && tenant.len() <= 255
                && !tenant.chars().any(char::is_control)
        })
        .ok_or_else(|| wasm_bindgen::JsValue::from_str("Blog discussion tenant is invalid"))?;
    if shared
        .as_ref()
        .is_some_and(|(expected, _)| expected != &tenant)
    {
        return Err(wasm_bindgen::JsValue::from_str(
            "Blog tenant differs from the shared Auth owner",
        ));
    }
    let serialized = root
        .get_attribute("data-discussion")
        .ok_or_else(|| wasm_bindgen::JsValue::from_str("Blog discussion payload is missing"))?;
    let props = serde_json::from_str::<rustok_blog_storefront::BlogDiscussionProps>(&serialized)
        .map_err(|_| wasm_bindgen::JsValue::from_str("Blog discussion payload is invalid"))?;
    console_error_panic_hook::set_once();
    root.set_attribute("data-blog-comment-client-mounted", "true")?;
    root.set_inner_html("");
    let handle = mount_to(root, move || {
        if let Some((_, auth)) = shared {
            provide_context(auth);
        }
        view! {
            <rustok_auth_ui::ui::leptos::AuthProvider tenant_slug=tenant>
                <rustok_blog_storefront::BlogDiscussion props />
            </rustok_auth_ui::ui::leptos::AuthProvider>
        }
    });
    if BLOG_RETIRED.with(std::cell::Cell::get) {
        drop(handle);
        return Err(wasm_bindgen::JsValue::from_str(
            "Blog discussion was retired during mount",
        ));
    }
    BLOG_UNMOUNT.with(|slot| *slot.borrow_mut() = Some(Box::new(move || drop(handle))));
    Ok(())
}

#[cfg(all(feature = "blog-comment-island", target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn stop_blog_comment_client() {
    BLOG_RETIRED.with(|retired| retired.set(true));
    if let Some(unmount) = BLOG_UNMOUNT.with(|slot| slot.borrow_mut().take()) {
        unmount();
    }
}

#[cfg(all(
    feature = "product-buyer-island",
    not(feature = "blog-comment-island"),
    target_arch = "wasm32"
))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn start_product_buyer_client() -> Result<(), wasm_bindgen::JsValue> {
    console_error_panic_hook::set_once();
    cart_buyer_client::start(None)
}

#[cfg(all(feature = "product-buyer-island", target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn stop_product_buyer_client() {
    cart_buyer_client::stop();
}

#[cfg(all(
    feature = "blog-comment-island",
    feature = "product-buyer-island",
    target_arch = "wasm32"
))]
thread_local! {
    static SHARED_AUTH_OWNER: std::cell::RefCell<Option<leptos::prelude::Owner>> = const { std::cell::RefCell::new(None) };
    static SHARED_RETIRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SHARED_MOUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(
    feature = "blog-comment-island",
    feature = "product-buyer-island",
    target_arch = "wasm32"
))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn start_combined_island_client() -> Result<(), wasm_bindgen::JsValue> {
    use leptos::prelude::*;
    use wasm_bindgen::{JsCast, JsValue};
    if SHARED_RETIRED.with(std::cell::Cell::get) {
        return Err(JsValue::from_str(
            "Combined storefront requires a fresh document",
        ));
    }
    if SHARED_AUTH_OWNER.with(|slot| slot.borrow().is_some()) {
        return Ok(());
    }
    if BLOG_UNMOUNT.with(|slot| slot.borrow().is_some()) || cart_buyer_client::is_started() {
        return Err(JsValue::from_str(
            "Independent storefront island already mounted",
        ));
    }
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| JsValue::from_str("Storefront document unavailable"))?;
    let hosts = document.query_selector_all("[data-rustok-storefront-tenant]")?;
    if hosts.length() != 1 {
        return Err(JsValue::from_str("Storefront tenant host is ambiguous"));
    }
    let host = hosts
        .item(0)
        .and_then(|node| node.dyn_into::<web_sys::Element>().ok())
        .ok_or_else(|| JsValue::from_str("Storefront tenant host is invalid"))?;
    let tenant = host
        .get_attribute("data-rustok-storefront-tenant")
        .filter(|value| {
            !value.is_empty()
                && value.trim() == value
                && value.len() <= 255
                && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| JsValue::from_str("Storefront tenant unavailable"))?;
    for selector in [
        "[data-blog-comment-island='true']",
        "[data-rustok-cart-host='true']",
    ] {
        let nodes = document.query_selector_all(selector)?;
        if nodes.length() != 1 || !nodes.item(0).is_some_and(|node| host.contains(Some(&node))) {
            return Err(JsValue::from_str(
                "Combined storefront mount is missing or ambiguous",
            ));
        }
    }
    console_error_panic_hook::set_once();
    let owner = Owner::new();
    let auth =
        owner.with(|| rustok_auth_ui::ui::leptos::provide_auth_context(Some(tenant.clone())));
    SHARED_AUTH_OWNER.with(|slot| *slot.borrow_mut() = Some(owner));
    SHARED_MOUNTING.with(|mounting| mounting.set(true));
    let result = cart_buyer_client::start(Some((tenant.clone(), auth.clone()))).and_then(|()| {
        if SHARED_RETIRED.with(std::cell::Cell::get) {
            return Err(JsValue::from_str(
                "Combined storefront retired during mount",
            ));
        }
        start_blog_comment_with_auth(Some((tenant, auth)))
    });
    SHARED_MOUNTING.with(|mounting| mounting.set(false));
    if result.is_err() || SHARED_RETIRED.with(std::cell::Cell::get) {
        stop_combined_island_client();
        return result.and(Err(JsValue::from_str(
            "Combined storefront retired during mount",
        )));
    }
    Ok(())
}

#[cfg(all(
    feature = "blog-comment-island",
    feature = "product-buyer-island",
    target_arch = "wasm32"
))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn stop_combined_island_client() {
    SHARED_RETIRED.with(|retired| retired.set(true));
    // Navigation listeners can run synchronously during component construction.
    // Let the mount return its handles before disposing the shared signals.
    if SHARED_MOUNTING.with(std::cell::Cell::get) {
        return;
    }
    stop_blog_comment_client();
    cart_buyer_client::stop();
    if let Some(owner) = SHARED_AUTH_OWNER.with(|slot| slot.borrow_mut().take()) {
        owner.cleanup();
    }
}

#[cfg(all(feature = "ssr", feature = "product-buyer-assets"))]
mod product_buyer_assets;

#[cfg(all(feature = "ssr", feature = "ui-forum"))]
mod forum_category_route;
#[cfg(all(feature = "ssr", feature = "ui-forum"))]
mod forum_topic_route;
#[cfg(feature = "ssr")]
mod locale_urls;
#[cfg(feature = "ssr")]
mod section_routes;

#[cfg(feature = "ssr")]
use axum::extract::{Request, State};
#[cfg(feature = "ssr")]
use axum::http::{
    HeaderMap, HeaderValue, StatusCode,
    header::{CACHE_CONTROL, ETAG, IF_NONE_MATCH, LOCATION},
};
#[cfg(feature = "ssr")]
use axum::middleware::{Next, from_fn, from_fn_with_state};
#[cfg(feature = "ssr")]
use axum::response::{Html, IntoResponse, Response};
#[cfg(feature = "ssr")]
use axum::{Extension, Router, extract::Path, routing::get};
#[cfg(feature = "ssr")]
use leptos::prelude::{ChildrenFn, IntoAny, Owner, RenderHtml, provide_context};
#[cfg(feature = "ssr")]
use leptos::view;
#[cfg(feature = "ssr")]
use rustok_auth_ui::ui::leptos::{
    AuthProvider, ServerAuthSnapshot, provide_server_auth_snapshot,
    ssr::{
        SnapshotTenant, apply_snapshot_cookie, is_document_navigation, mark_private,
        verified_snapshot_from_headers,
    },
};
#[cfg(feature = "ssr")]
use rustok_navigation_storefront::{
    StorefrontMenuLocation, StorefrontNavigationSnapshot, fetch_active_menu,
};
#[cfg(feature = "ssr")]
use rustok_web::CspNonce;

#[cfg(feature = "ssr")]
use crate::app::{StorefrontModulePage, StorefrontShell};
#[cfg(feature = "ssr")]
use crate::modules::{StorefrontPageLookup, init_modules, page_for_route_segment};
#[cfg(feature = "ssr")]
use crate::shared::context::enabled_modules::fetch_enabled_modules;
#[cfg(feature = "ssr")]
use crate::shared::context::pages_composition::{
    PAGES_STOREFRONT_REVALIDATE_CACHE_CONTROL, if_none_match_matches,
    pages_storefront_composition_etag,
};
#[cfg(feature = "ssr")]
use crate::shared::context::seo_page_context::{ResolvedSeoPageContext, fetch_seo_page_context};

#[cfg(feature = "ssr")]
const DEFAULT_STOREFRONT_LOCALE: &str = "en";
#[cfg(feature = "ssr")]
const PAGES_ROUTE_SEGMENT: &str = "pages";
#[cfg(feature = "ssr")]
const PRIVATE_NO_STORE: &str = "private, no-store";

#[cfg(feature = "ssr")]
fn render_document(
    locale: &str,
    title: &str,
    extra_head: &str,
    app_html: String,
    csp_nonce: Option<&CspNonce>,
    enabled_modules: &[String],
) -> String {
    let (needs_blog, needs_buyer) =
        enabled_module_events::required_islands(enabled_modules, &app_html);
    let combined = cfg!(all(
        feature = "blog-comment-assets",
        feature = "product-buyer-assets"
    )) && needs_blog
        && needs_buyer;
    let comment_bootstrap = if cfg!(feature = "blog-comment-assets") && needs_blog && !combined {
        csp_nonce.map(|nonce| {
            format!(
                r#"<script nonce="{}" type="module" src="/assets/blog-comment-bootstrap.js"></script>"#,
                nonce.as_str()
            )
        })
        .unwrap_or_default()
    } else {
        String::new()
    };
    let buyer_bootstrap = if cfg!(feature = "product-buyer-assets") && needs_buyer {
        csp_nonce.map(|nonce| {
            let marker = if combined { r#" data-rustok-combined-islands="true""# } else { "" };
            format!(r#"<script nonce="{}" type="module" src="/assets/product-buyer-bootstrap.js"{marker}></script>"#, nonce.as_str())
        }).unwrap_or_default()
    } else {
        String::new()
    };
    let product_detail_bootstrap =
        if enabled_modules.iter().any(|module| module == "product")
            && (app_html.contains(r#"data-product-gallery="true""#)
                || app_html.contains(r#"data-product-share="true""#)
                || app_html.contains(r#"data-product-detail-tabs="true""#))
        {
            csp_nonce.map(|nonce| {
            format!(
                r#"<script nonce="{}" type="module" src="/assets/product-detail.js"></script>"#,
                nonce.as_str()
            )
        }).unwrap_or_default()
        } else {
            String::new()
        };
    let product_catalog_bootstrap = if enabled_modules.iter().any(|module| module == "product")
        && app_html.contains(r#"data-product-catalog-navigation="true""#)
    {
        csp_nonce.map(|nonce| {
            format!(
                r#"<script nonce="{}" type="module" src="/assets/product-catalog.js"></script>"#,
                nonce.as_str()
            )
        }).unwrap_or_default()
    } else {
        String::new()
    };
    format!(
        r#"<!DOCTYPE html>
<html lang="{locale}">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{title}</title>
  {extra_head}
  <link rel="stylesheet" href="/assets/app.css" />
</head>
<body>
  <div id="app">{app_html}</div>
  {comment_bootstrap}
  {buyer_bootstrap}
  {product_detail_bootstrap}
  {product_catalog_bootstrap}
</body>
</html>"#,
        locale = rustok_core::html_escape(locale),
        title = rustok_core::html_escape(title),
        extra_head = extra_head,
        app_html = app_html,
        comment_bootstrap = comment_bootstrap,
        buyer_bootstrap = buyer_bootstrap,
        product_detail_bootstrap = product_detail_bootstrap,
        product_catalog_bootstrap = product_catalog_bootstrap,
    )
}

#[cfg(feature = "ssr")]
async fn read_storefront_modules() -> Result<Vec<String>, ()> {
    fetch_enabled_modules().await.map_err(|err| {
        tracing::warn!("failed to fetch enabled modules for storefront SSR: {err}");
    })
}

#[cfg(feature = "ssr")]
fn render_policy_error_document(locale: &str, csp_nonce: Option<&CspNonce>) -> String {
    let owner = Owner::new();
    let app_html = owner.with(|| {
        view! {
            <crate::shared::context::enabled_modules::ModulePolicyReadError locale=locale.to_string() />
        }
        .to_html()
    });
    render_document(locale, "RusToK Storefront", "", app_html, csp_nonce, &[])
}

#[cfg(feature = "ssr")]
fn policy_document_response(
    result: Result<String, ()>,
    locale: &str,
    csp_nonce: Option<&CspNonce>,
) -> Response {
    match result {
        Ok(html) => storefront_html_response(html),
        Err(()) => {
            let mut response =
                Html(render_policy_error_document(locale, csp_nonce)).into_response();
            *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
            response
                .headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(PRIVATE_NO_STORE));
            response
        }
    }
}

#[cfg(feature = "ssr")]
pub async fn render_shell(
    locale: &str,
    query_params: std::collections::HashMap<String, String>,
) -> String {
    render_shell_with_nonce(locale, query_params, None)
        .await
        .unwrap_or_else(|()| render_policy_error_document(locale, None))
}

#[cfg(feature = "ssr")]
async fn render_shell_with_nonce(
    locale: &str,
    query_params: std::collections::HashMap<String, String>,
    csp_nonce: Option<&CspNonce>,
) -> Result<String, ()> {
    let enabled_modules = read_storefront_modules().await?;
    Ok(render_shell_with_modules(locale, query_params, enabled_modules, csp_nonce).await)
}

#[cfg(feature = "ssr")]
async fn render_shell_with_modules(
    locale: &str,
    query_params: std::collections::HashMap<String, String>,
    enabled_modules: Vec<String>,
    csp_nonce: Option<&CspNonce>,
) -> String {
    let published_home = if enabled_modules.iter().any(|module| module == "pages") {
        rustok_pages_storefront::read_published_storefront_home(locale).await
    } else {
        None
    };
    render_shell_document(
        locale,
        query_params,
        enabled_modules,
        csp_nonce,
        published_home,
    )
    .await
}

#[cfg(feature = "ssr")]
async fn render_shell_document(
    locale: &str,
    query_params: std::collections::HashMap<String, String>,
    enabled_modules: Vec<String>,
    csp_nonce: Option<&CspNonce>,
    published_home: Option<rustok_pages_storefront::PublishedStorefrontHome>,
) -> String {
    let (title, description, landing) = published_home.map_or((None, None, None), |home| {
        (home.title, home.description, Some(home.landing))
    });
    let locale_owned = locale.to_string();
    // Pages can render a published landing in the home slot as well as on a module route.
    let surface_nonce = csp_nonce.and_then(|nonce| rustok_ui_core::UiCspNonce::new(nonce.as_str()));

    let section_shortcuts = crate::widgets::section_navigation::SectionShortcuts::for_document(
        locale,
        &enabled_modules,
    )
    .await;

    let owner = Owner::new();
    let shell_modules = enabled_modules.clone();
    let app_html = owner
        .with(|| {
            provide_context(section_shortcuts);
            if let Some(nonce) = surface_nonce {
                provide_context(nonce);
            }
            let locale = locale_owned.clone();
            let published_home = landing.map(|landing| -> ChildrenFn {
                std::sync::Arc::new(move || {
                    view! { <rustok_pages_storefront::PublishedLandingBody landing=landing.clone() /> }
                        .into_any()
                })
            });
            let stream = view! {
                <AuthProvider>
                    <StorefrontShell
                        locale=locale
                        enabled_modules=shell_modules
                        query_params=query_params
                        published_home=published_home
                    />
                </AuthProvider>
            }
            .to_html_stream_in_order();
            leptos::reactive::computed::ScopedFuture::new(async move {
                futures::StreamExt::collect::<String>(stream).await
            })
        })
        .await;
    let mut extra_head = format!(
        r#"<meta name="rustok-enabled-modules" content="{}" />"#,
        rustok_core::html_escape(&enabled_modules.join(","))
    );
    if locale_urls::current().is_some() {
        extra_head.push_str(&format!(
            r#"<link rel="canonical" href="/{}" />"#,
            rustok_core::html_escape(locale)
        ));
    }
    if let Some(description) = description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        extra_head.push_str(&format!(
            r#"<meta name="description" content="{}" />"#,
            rustok_core::html_escape(description),
        ));
    }
    render_document(
        locale,
        title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("RusToK Storefront"),
        &extra_head,
        app_html,
        csp_nonce,
        &enabled_modules,
    )
}

#[cfg(feature = "ssr")]
fn storefront_html_response(html: String) -> Response {
    // Only the canonical Pages composition path has an explicit revalidation contract.
    let mut response = Html(html).into_response();
    mark_private(&mut response);
    response
}

#[cfg(feature = "ssr")]
async fn render_shell_response(
    locale: &str,
    query_params: std::collections::HashMap<String, String>,
    csp_nonce: Option<&CspNonce>,
) -> Response {
    let result = render_shell_with_nonce(locale, query_params, csp_nonce).await;
    policy_document_response(result, locale, csp_nonce)
}

#[cfg(feature = "ssr")]
pub async fn render_module_page(
    locale: &str,
    route_segment: &str,
    query_params: std::collections::HashMap<String, String>,
    seo_context: Option<&ResolvedSeoPageContext>,
) -> String {
    render_module_page_with_nonce(locale, route_segment, query_params, seo_context, None, None)
        .await
        .unwrap_or_else(|()| render_policy_error_document(locale, None))
}

#[cfg(feature = "ssr")]
async fn render_module_page_with_nonce(
    locale: &str,
    route_segment: &str,
    query_params: std::collections::HashMap<String, String>,
    seo_context: Option<&ResolvedSeoPageContext>,
    csp_nonce: Option<&CspNonce>,
    navigation_snapshot: Option<StorefrontNavigationSnapshot>,
) -> Result<String, ()> {
    let enabled_modules = read_storefront_modules().await?;
    Ok(render_module_page_with_modules(
        locale,
        route_segment,
        query_params,
        seo_context,
        csp_nonce,
        navigation_snapshot,
        enabled_modules,
        None,
    )
    .await)
}

#[cfg(feature = "ssr")]
fn section_home_for_document(
    route_segment: &str,
    query: &std::collections::HashMap<String, String>,
    modules: &[String],
) -> Option<rustok_pages_storefront::StorefrontSection> {
    use rustok_pages_storefront::StorefrontSection;
    let enabled = |slug: &str| modules.iter().any(|module| module == slug);
    if !enabled("pages") {
        return None;
    }
    let section = match route_segment {
        "shop" if cfg!(feature = "ui-commerce") && enabled("product") => StorefrontSection::Shop,
        "blog" if cfg!(feature = "ui-blog") && query.keys().all(|key| key == "lang") => {
            StorefrontSection::Blog
        }
        "forum" if cfg!(feature = "ui-forum") => {
            if query
                .get("category")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            {
                StorefrontSection::ForumCategory
            } else if query
                .get("topic")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            {
                StorefrontSection::ForumTopic
            } else {
                StorefrontSection::Forum
            }
        }
        _ => return None,
    };
    enabled(section.module_slug()).then_some(section)
}

#[cfg(feature = "ssr")]
#[derive(Clone)]
pub(crate) struct SectionDocumentLinks {
    pub(crate) canonical: String,
    pub(crate) language_paths: std::collections::HashMap<String, String>,
}

#[cfg(feature = "ssr")]
impl SectionDocumentLinks {
    pub(crate) fn language_path(&self, locale: &str) -> Option<&str> {
        self.language_paths.get(locale).map(String::as_str)
    }
}

#[cfg(all(feature = "ssr", feature = "ui-commerce"))]
fn is_shop_path_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 64
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[cfg(all(feature = "ssr", feature = "ui-commerce"))]
async fn shop_document_response(
    prefix: Option<&str>,
    requested_segment: &str,
    admission: Option<&rustok_api::SiteLocaleAdmission>,
    nonce: Option<&CspNonce>,
    query: std::collections::HashMap<String, String>,
) -> Option<Response> {
    use rustok_commerce_storefront::DEFAULT_SHOP_SEGMENT;

    let legacy = requested_segment == DEFAULT_SHOP_SEGMENT;
    if !is_shop_path_segment(requested_segment) {
        return None;
    }
    let default_locale = admission
        .map(|policy| policy.default_locale())
        .unwrap_or(DEFAULT_STOREFRONT_LOCALE);
    let locales = admission
        .map(|policy| {
            policy
                .enabled_locales()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|locales| !locales.is_empty())
        .unwrap_or_else(|| vec![default_locale.to_owned()]);
    let locale = match prefix {
        Some(prefix) => normalize_storefront_locale(prefix)
            .filter(|locale| locales.iter().any(|enabled| enabled == locale)),
        None => Some(
            locale_urls::current()
                .filter(|mode| mode.bare)
                .map_or_else(|| default_locale.to_owned(), |mode| mode.locale),
        ),
    };
    let Some(locale) = locale else {
        return legacy.then(|| module_route_not_found(default_locale, nonce));
    };
    let Ok(modules) = read_storefront_modules().await else {
        return legacy.then(|| policy_document_response(Err(()), &locale, nonce));
    };
    if !modules.iter().any(|module| module == "commerce")
        || !matches!(module_route_lookup("products", &modules), StorefrontPageLookup::Found(page) if page.module_slug == "product")
    {
        return legacy.then(|| module_route_not_found(&locale, nonce));
    }
    let routes = match rustok_commerce_storefront::read_admitted_shop_routes(&locales).await {
        Ok(Some(routes)) => routes,
        Ok(None) => return legacy.then(|| module_route_not_found(&locale, nonce)),
        Err(_) => return legacy.then(|| policy_document_response(Err(()), &locale, nonce)),
    };
    // Relative, fully reconstructible locations only. Re-check the path parts
    // before using owner output in an HTTP Location or the public head.
    let paths: std::collections::HashMap<_, _> = routes
        .iter()
        .filter_map(|route| {
            let locale = normalize_storefront_locale(&route.locale)?;
            let segment = route.segment.as_str();
            if !locales.contains(&locale) || !is_shop_path_segment(segment) {
                return None;
            }
            let path = format!("/{locale}/{segment}");
            Some((locale, path))
        })
        .collect();
    let canonical = paths.get(&locale)?.clone();
    let owner_segment = canonical.rsplit('/').next()?;
    if requested_segment != owner_segment && !legacy {
        return None;
    }
    let requested_path = match prefix {
        Some(locale) => format!("/{locale}/{requested_segment}"),
        None => format!("/{requested_segment}"),
    };
    if let Some(mode) = locale_urls::current() {
        let bare_path = format!("/{owner_segment}");
        if prefix.is_some() && mode.redirect_shopper {
            return Some(locale_urls::shopper_redirect(&bare_path, &locale, query));
        }
        if prefix.is_none() && mode.bare {
            if requested_segment != owner_segment {
                let target = locale_urls::with_safe_query(&bare_path, query);
                return Some(redirect_response(&target, Some(307)));
            }
        } else if canonical != requested_path {
            return Some(redirect_response(&canonical, Some(307)));
        }
    } else if canonical != requested_path {
        return Some(redirect_response(&canonical, Some(307)));
    }
    let links = SectionDocumentLinks {
        canonical,
        language_paths: paths,
    };
    Some(storefront_html_response(
        render_module_page_with_modules(
            locale.as_str(),
            "shop",
            query,
            None,
            nonce,
            None,
            modules,
            Some(links),
        )
        .await,
    ))
}

#[cfg(feature = "ssr")]
fn with_section_routes(router: Router) -> Router {
    #[cfg(feature = "ui-commerce")]
    let router = router.route(
        "/shop",
        get(
            |nonce: Option<Extension<CspNonce>>,
             admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
             axum::extract::Query(query): axum::extract::Query<
                std::collections::HashMap<String, String>,
            >| async move {
                let nonce = nonce.as_ref().map(|Extension(value)| value);
                let admission = admission.as_ref().map(|Extension(policy)| policy);
                shop_document_response(None, "shop", admission, nonce, query)
                    .await
                    .unwrap_or_else(|| {
                        module_route_not_found(
                            admission
                                .map(|policy| policy.default_locale())
                                .unwrap_or(DEFAULT_STOREFRONT_LOCALE),
                            nonce,
                        )
                    })
            },
        ),
    );
    router.route(
        "/{locale}/{section_slug}",
        get(
            |Path((prefix, segment)): Path<(String, String)>,
             nonce: Option<Extension<CspNonce>>,
             admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
             axum::extract::Query(query): axum::extract::Query<
                std::collections::HashMap<String, String>,
            >| async move {
                let nonce = nonce.as_ref().map(|Extension(value)| value);
                let admission = admission.as_ref().map(|Extension(policy)| policy);
                let error_locale = resolve_storefront_locale(Some(&prefix), &query, admission);
                if let Some(section) = section_routes::custom_index_response(
                    Some(&prefix),
                    &segment,
                    admission,
                    nonce,
                    &query,
                )
                .await
                {
                    return section;
                }
                #[cfg(feature = "ui-commerce")]
                if let Some(shop) =
                    shop_document_response(Some(&prefix), &segment, admission, nonce, query).await
                {
                    return shop;
                }
                module_route_not_found(&error_locale, nonce)
            },
        ),
    )
}

#[cfg(feature = "ssr")]
async fn render_module_page_with_modules(
    locale: &str,
    route_segment: &str,
    query_params: std::collections::HashMap<String, String>,
    seo_context: Option<&ResolvedSeoPageContext>,
    csp_nonce: Option<&CspNonce>,
    navigation_snapshot: Option<StorefrontNavigationSnapshot>,
    enabled_modules: Vec<String>,
    section_links: Option<SectionDocumentLinks>,
) -> String {
    let locale_owned = locale.to_string();
    let route_segment_owned = route_segment.to_string();
    // The trusted per-response nonce must reach module-owned inline styles and scripts.
    let surface_nonce = csp_nonce.and_then(|nonce| rustok_ui_core::UiCspNonce::new(nonce.as_str()));
    let compose_category_layout = surface_nonce.is_some()
        && ["pages", "commerce", "product"].iter().all(|slug| {
            enabled_modules
                .iter()
                .any(|enabled| enabled.as_str() == *slug)
        });

    let section_home = surface_nonce
        .is_some()
        .then(|| section_home_for_document(route_segment, &query_params, &enabled_modules))
        .flatten();

    let section_shortcuts = crate::widgets::section_navigation::SectionShortcuts::for_document(
        locale,
        &enabled_modules,
    )
    .await;

    let owner = Owner::new();
    let page_modules = enabled_modules.clone();
    let head_links = section_links.clone();
    let app_html = owner
        .with(|| {
            #[cfg(feature = "ui-blog")]
            if route_segment == "blog" && let Some(href) = section_shortcuts.href_for("blog") {
                provide_context(rustok_blog_storefront::BlogIndexHref(href.to_owned()));
            }
            provide_context(section_shortcuts);
            if let Some(nonce) = surface_nonce {
                provide_context(nonce);
            }
            if let Some(links) = section_links {
                provide_context(links);
            }
            if let Some(snapshot) = navigation_snapshot {
                provide_context(snapshot);
            }
            let locale = locale_owned.clone();
            let route_segment = route_segment_owned.clone();
            if compose_category_layout {
                let layout_locale = locale.clone();
                provide_context(rustok_product_storefront::CatalogCategoryDecoration(
                    std::sync::Arc::new(move || {
                        view! {
                            <rustok_pages_storefront::PublishedStorefrontCategoryLayout locale=layout_locale.clone() />
                        }.into_any()
                    }),
                ));
            }
            if let Some(section) = section_home {
                let layout_locale = locale.clone();
                provide_context(crate::app::StorefrontSectionDecoration(
                    std::sync::Arc::new(move |fallback, shop_slot, blog_slot, forum_slot| {
                        view! {
                            <rustok_pages_storefront::PublishedStorefrontSectionHome
                                locale=layout_locale.clone() section fallback shop_slot blog_slot forum_slot
                            />
                        }.into_any()
                    }),
                ));
            }
            let stream = view! {
                <AuthProvider>
                    <StorefrontModulePage
                        locale=locale
                        enabled_modules=page_modules
                        route_segment=route_segment
                        query_params=query_params
                    />
                </AuthProvider>
            }
            .to_html_stream_in_order();
            leptos::reactive::computed::ScopedFuture::new(async move {
                futures::StreamExt::collect::<String>(stream).await
            })
        })
        .await;
    let title = seo_context
        .map(|context| {
            if context.document.title.trim().is_empty() {
                "RusToK Module Storefront".to_string()
            } else {
                context.document.title.clone()
            }
        })
        .unwrap_or_else(|| "RusToK Module Storefront".to_string());
    #[cfg(feature = "ui-commerce")]
    let title = if route_segment == "shop" {
        rustok_commerce_storefront::shop_home_title(locale)
    } else {
        title
    };
    let head_html = seo_context
        .map(|context| {
            let Some(links) = head_links.as_ref() else {
                return build_seo_head(context, csp_nonce);
            };
            let mut context = context.clone();
            context.route.canonical_url = links.canonical.clone();
            let mut paths = links.language_paths.iter().collect::<Vec<_>>();
            paths.sort_unstable_by(|a, b| a.0.cmp(b.0));
            context.route.alternates = paths
                .into_iter()
                .map(|(locale, href)| {
                    crate::shared::context::seo_page_context::ResolvedSeoAlternateLink {
                        locale: locale.clone(),
                        href: href.clone(),
                        x_default: false,
                    }
                })
                .collect();
            context.document.link_tags.retain(|link| {
                !link.rel.eq_ignore_ascii_case("canonical")
                    && !(link.rel.eq_ignore_ascii_case("alternate") && link.hreflang.is_some())
            });
            build_seo_head(&context, csp_nonce)
        })
        .unwrap_or_default();
    let modules_meta = format!(
        r#"<meta name="rustok-enabled-modules" content="{}" />"#,
        rustok_core::html_escape(&enabled_modules.join(","))
    );
    let mut head = head_html;
    if seo_context.is_none()
        && let Some(links) = head_links
    {
        head.push_str(&format!(
            r#"<link rel="canonical" href="{}" />"#,
            rustok_core::html_escape(&links.canonical)
        ));
        let mut paths = links.language_paths.iter().collect::<Vec<_>>();
        paths.sort_unstable_by(|a, b| a.0.cmp(b.0));
        for (locale, href) in paths {
            head.push_str(&format!(
                r#"<link rel="alternate" hreflang="{}" href="{}" />"#,
                rustok_core::html_escape(locale),
                rustok_core::html_escape(href)
            ));
        }
    }
    if !head.is_empty() {
        head.push('\n');
    }
    head.push_str(&modules_meta);
    render_document(
        locale,
        title.as_str(),
        head.as_str(),
        app_html,
        csp_nonce,
        &enabled_modules,
    )
}

#[cfg(feature = "ssr")]
async fn resolve_pages_route_response(
    locale: &str,
    route_segment: &str,
    query_params: &std::collections::HashMap<String, String>,
    locale_path_prefix: Option<&str>,
) -> Result<Option<rustok_pages_storefront::StorefrontPageRouteDecision>, Response> {
    if route_segment != PAGES_ROUTE_SEGMENT {
        return Ok(None);
    }
    let Some(page_slug) = query_params
        .get("slug")
        .map(String::as_str)
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
    else {
        return Ok(None);
    };

    let decision = match rustok_pages_storefront::resolve_storefront_page_route(
        page_slug.to_string(),
        Some(locale.to_string()),
    )
    .await
    {
        Ok(decision) => decision,
        Err(error) => {
            tracing::error!("failed to resolve Pages host route: {error}");
            return Err(private_status_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Page route resolution is temporarily unavailable",
            ));
        }
    };

    if let Some(response) =
        pages_route_response_from_decision(locale, locale_path_prefix, page_slug, &decision)
    {
        Err(response)
    } else {
        Ok(Some(decision))
    }
}

#[cfg(feature = "ssr")]
fn pages_route_response_from_decision(
    locale: &str,
    locale_path_prefix: Option<&str>,
    requested_slug: &str,
    decision: &rustok_pages_storefront::StorefrontPageRouteDecision,
) -> Option<Response> {
    use rustok_pages_storefront::StorefrontPageRouteDisposition;

    match decision.disposition {
        StorefrontPageRouteDisposition::Canonical => {
            let canonical_path = match decision.canonical_path.as_deref() {
                Some(path) => path,
                None => {
                    return Some(private_status_response(
                        StatusCode::CONFLICT,
                        "Canonical page route is incomplete",
                    ));
                }
            };
            let canonical_slug = match decision.canonical_slug.as_deref() {
                Some(slug) => slug,
                None => {
                    return Some(private_status_response(
                        StatusCode::CONFLICT,
                        "Canonical page route is incomplete",
                    ));
                }
            };
            let locale_is_canonical = locale_path_prefix == Some(locale)
                || (locale_path_prefix.is_none() && locale_urls::bare_navigation());
            let slug_is_canonical = requested_slug == canonical_slug;
            if locale_is_canonical && slug_is_canonical {
                None
            } else {
                Some(private_permanent_redirect(
                    locale_urls::presentation_location(canonical_path, locale),
                ))
            }
        }
        StorefrontPageRouteDisposition::Redirect => decision
            .canonical_path
            .as_deref()
            .map(|path| {
                private_permanent_redirect(locale_urls::presentation_location(path, locale))
            })
            .or_else(|| {
                Some(private_status_response(
                    StatusCode::CONFLICT,
                    "Redirect page route is missing its canonical target",
                ))
            }),
        StorefrontPageRouteDisposition::Gone => Some(private_status_response(
            StatusCode::GONE,
            "This page route is no longer available",
        )),
        StorefrontPageRouteDisposition::NotFound => Some(private_status_response(
            StatusCode::NOT_FOUND,
            "Page route not found",
        )),
        StorefrontPageRouteDisposition::Conflict => Some(private_status_response(
            StatusCode::CONFLICT,
            "Page route cannot be resolved safely",
        )),
    }
}

#[cfg(feature = "ssr")]
async fn fetch_pages_navigation_snapshot(locale: &str) -> StorefrontNavigationSnapshot {
    let locale = Some(locale.to_string());
    let (header, footer) = tokio::join!(
        fetch_active_menu(StorefrontMenuLocation::Header, locale.clone()),
        fetch_active_menu(StorefrontMenuLocation::Footer, locale),
    );
    StorefrontNavigationSnapshot {
        header: match header {
            Ok(menu) => menu,
            Err(error) => {
                tracing::warn!(%error, "Pages storefront header navigation load failed");
                None
            }
        },
        footer: match footer {
            Ok(menu) => menu,
            Err(error) => {
                tracing::warn!(%error, "Pages storefront footer navigation load failed");
                None
            }
        },
    }
}

#[cfg(feature = "ssr")]
async fn render_canonical_pages_response(
    locale: &str,
    route_segment: &str,
    query_params: std::collections::HashMap<String, String>,
    decision: rustok_pages_storefront::StorefrontPageRouteDecision,
    csp_nonce: Option<&CspNonce>,
    if_none_match: Option<&str>,
    enabled_modules: Vec<String>,
) -> Response {
    let seo_context = match fetch_seo_page_context(locale, route_segment, &query_params).await {
        Ok(Some(resolved)) => {
            if let Some(redirect) = resolved.route.redirect.as_ref() {
                return redirect_response(redirect.target_url.as_str(), Some(redirect.status_code));
            }
            Some(resolved)
        }
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(%error, "Pages storefront SEO composition load failed");
            None
        }
    };
    let navigation = fetch_pages_navigation_snapshot(locale).await;
    let html = render_module_page_with_modules(
        locale,
        route_segment,
        query_params,
        seo_context.as_ref(),
        csp_nonce,
        Some(navigation.clone()),
        enabled_modules,
        None,
    )
    .await;
    let etag = if csp_nonce.is_some() || locale_urls::bare_navigation() {
        None
    } else {
        pages_storefront_composition_etag(
            locale,
            &decision,
            &seo_context,
            &navigation,
            html.as_str(),
        )
    };
    canonical_composition_response(html, etag, if_none_match, csp_nonce.is_some())
}

#[cfg(feature = "ssr")]
fn canonical_composition_response(
    html: String,
    etag: Option<String>,
    if_none_match: Option<&str>,
    has_nonce: bool,
) -> Response {
    // A nonce-bearing response must never reuse a cached document, even if a caller supplied
    // an ETag or the nonce happened not to appear in the body we rendered this time.
    let etag = if has_nonce { None } else { etag };
    if let Some(etag) = etag.as_deref()
        && if_none_match_matches(if_none_match, etag)
    {
        return not_modified_composition_response(etag);
    }

    let mut response = Html(html).into_response();
    if let Some(etag) = etag {
        apply_composition_headers(&mut response, etag.as_str());
    } else {
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(PRIVATE_NO_STORE));
    }
    response
}

#[cfg(feature = "ssr")]
fn apply_composition_headers(response: &mut Response, etag: &str) {
    let Ok(etag) = HeaderValue::from_str(etag) else {
        return;
    };
    response.headers_mut().insert(ETAG, etag);
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static(PAGES_STOREFRONT_REVALIDATE_CACHE_CONTROL),
    );
}

#[cfg(feature = "ssr")]
fn not_modified_composition_response(etag: &str) -> Response {
    let mut response = StatusCode::NOT_MODIFIED.into_response();
    apply_composition_headers(&mut response, etag);
    response
}

#[cfg(feature = "ssr")]
fn private_permanent_redirect(location: &str) -> Response {
    redirect_response(location, Some(308))
}

#[cfg(feature = "ssr")]
fn private_status_response(status: StatusCode, message: &'static str) -> Response {
    (status, [(CACHE_CONTROL, PRIVATE_NO_STORE)], message).into_response()
}

#[cfg(feature = "ssr")]
fn module_route_lookup(route_segment: &str, enabled_modules: &[String]) -> StorefrontPageLookup {
    init_modules();
    let enabled = enabled_modules.iter().cloned().collect();
    page_for_route_segment(route_segment, Some(&enabled))
}

#[cfg(feature = "ssr")]
fn module_route_not_found(locale: &str, csp_nonce: Option<&CspNonce>) -> Response {
    let owner = Owner::new();
    let body = owner.with(|| {
        view! { <crate::app::StorefrontRouteNotFound locale=locale.to_string() /> }.to_html()
    });
    let html = render_document(locale, "RusToK Storefront", "", body, csp_nonce, &[]);
    let mut response = storefront_html_response(html);
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
        .headers_mut()
        .insert("x-robots-tag", HeaderValue::from_static("noindex"));
    response
}

/// Canonical owner-specific routes must have a mounted, enabled page before
/// consulting their owner. Reuse the admitted module projection for rendering.
#[cfg(all(feature = "ssr", feature = "ui-forum"))]
async fn admit_registered_module_route(
    route_segment: &str,
    locale: &str,
    csp_nonce: Option<&CspNonce>,
) -> Result<Vec<String>, Response> {
    let modules = read_storefront_modules()
        .await
        .map_err(|()| policy_document_response(Err(()), locale, csp_nonce))?;
    if !matches!(
        module_route_lookup(route_segment, &modules),
        StorefrontPageLookup::Found(_)
    ) {
        return Err(module_route_not_found(locale, csp_nonce));
    }
    Ok(modules)
}

#[cfg(feature = "ssr")]
fn unregistered_route_response(
    locale: &str,
    csp_nonce: Option<&CspNonce>,
    seo: Result<Option<ResolvedSeoPageContext>, crate::shared::api::ApiError>,
) -> Response {
    match seo {
        Ok(Some(resolved)) => {
            if let Some(redirect) = resolved.route.redirect.as_ref() {
                return redirect_response(&redirect.target_url, Some(redirect.status_code));
            }
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%error, "failed to resolve storefront SEO alias");
            // No mounted page exists, so an unavailable alias reader cannot prove absence.
            return private_status_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Storefront route resolution is temporarily unavailable",
            );
        }
    }
    module_route_not_found(locale, csp_nonce)
}

#[cfg(feature = "ssr")]
async fn render_module_page_response(
    locale: &str,
    route_segment: &str,
    query_params: std::collections::HashMap<String, String>,
    locale_path_prefix: Option<&str>,
    csp_nonce: Option<&CspNonce>,
    if_none_match: Option<&str>,
) -> Response {
    let enabled_modules = match read_storefront_modules().await {
        Ok(modules) => modules,
        Err(()) => return policy_document_response(Err(()), locale, csp_nonce),
    };
    render_admitted_module_page_response(
        locale,
        route_segment,
        query_params,
        locale_path_prefix,
        csp_nonce,
        if_none_match,
        enabled_modules,
        None,
    )
    .await
}

#[cfg(feature = "ssr")]
async fn render_admitted_module_page_response(
    locale: &str,
    route_segment: &str,
    query_params: std::collections::HashMap<String, String>,
    locale_path_prefix: Option<&str>,
    csp_nonce: Option<&CspNonce>,
    if_none_match: Option<&str>,
    enabled_modules: Vec<String>,
    section_links: Option<SectionDocumentLinks>,
) -> Response {
    let pinned_product =
        matches!(route_segment, "product" | "products") && query_params.contains_key("product_id");
    match module_route_lookup(route_segment, &enabled_modules) {
        StorefrontPageLookup::Disabled => return module_route_not_found(locale, csp_nonce),
        StorefrontPageLookup::Missing => {
            // SEO owns explicit legacy aliases even when no local page is mounted
            // at the source URL. Never render a missing page as a successful document.
            if pinned_product {
                return module_route_not_found(locale, csp_nonce);
            }
            return unregistered_route_response(
                locale,
                csp_nonce,
                fetch_seo_page_context(locale, route_segment, &query_params).await,
            );
        }
        StorefrontPageLookup::Found(_) => {}
    }
    let section_links = match section_links {
        Some(links) => Some(links),
        None => match section_routes::resolve_legacy_index(
            locale,
            route_segment,
            locale_path_prefix,
            &query_params,
        )
        .await
        {
            Ok(links) => links,
            Err(redirect) => return redirect,
        },
    };
    let pages_decision = match resolve_pages_route_response(
        locale,
        route_segment,
        &query_params,
        locale_path_prefix,
    )
    .await
    {
        Ok(decision) => decision,
        Err(response) => return response,
    };
    if let Some(decision) = pages_decision {
        return render_canonical_pages_response(
            locale,
            route_segment,
            query_params,
            decision,
            csp_nonce,
            if_none_match,
            enabled_modules,
        )
        .await;
    }

    let seo_context = if pinned_product {
        // A pinned Product UUID must not inherit another Product's handle-based SEO.
        None
    } else {
        match fetch_seo_page_context(locale, route_segment, &query_params).await {
            Ok(Some(resolved)) => {
                if section_links.is_none()
                    && let Some(redirect) = resolved.route.redirect.as_ref()
                {
                    return redirect_response(
                        redirect.target_url.as_str(),
                        Some(redirect.status_code),
                    );
                }
                Some(resolved)
            }
            Ok(None) => None,
            Err(error) => {
                // The content-only resolver does not carry the request channel or
                // the SEO provider's public visibility admission. Do not use it
                // to publish redirects when the authoritative SEO read failed.
                tracing::warn!(%error, "failed to resolve SEO page context for storefront SSR");
                None
            }
        }
    };
    let html = render_module_page_with_modules(
        locale,
        route_segment,
        query_params,
        seo_context.as_ref(),
        csp_nonce,
        None,
        enabled_modules,
        section_links,
    )
    .await;
    let mut response = storefront_html_response(html);
    if pinned_product {
        response
            .headers_mut()
            .insert("x-robots-tag", HeaderValue::from_static("noindex"));
    }
    response
}

#[cfg(feature = "ssr")]
fn redirect_response(location: &str, status_code: Option<i32>) -> Response {
    let status = match status_code.unwrap_or(308) {
        301 => StatusCode::MOVED_PERMANENTLY,
        302 => StatusCode::FOUND,
        307 => StatusCode::TEMPORARY_REDIRECT,
        308 => StatusCode::PERMANENT_REDIRECT,
        _ => {
            tracing::warn!("storefront received an unsupported redirect status");
            return private_status_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Storefront redirect is temporarily unavailable",
            );
        }
    };
    let location = match HeaderValue::from_str(location) {
        Ok(value) if !location.trim().is_empty() => value,
        _ => {
            tracing::warn!("storefront received an invalid redirect header");
            return private_status_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Storefront redirect is temporarily unavailable",
            );
        }
    };
    // Redirects vary by current tenant, channel, locale and owner admission.
    // Even permanent redirect status codes must not outlive that decision.
    let mut response = (status, [(LOCATION, location)]).into_response();
    mark_private(&mut response);
    response
}

#[cfg(feature = "ssr")]
fn build_seo_head(context: &ResolvedSeoPageContext, csp_nonce: Option<&CspNonce>) -> String {
    let context = crate::shared::context::seo_page_context::to_seo_page_context(context);
    rustok_seo_storefront::render_head_html_with_nonce(&context, csp_nonce.map(|n| n.as_str()))
}

#[cfg(feature = "ssr")]
fn normalize_storefront_locale(raw: &str) -> Option<String> {
    rustok_api::normalize_locale_tag(raw)
}

#[cfg(feature = "ssr")]
fn resolve_storefront_locale(
    locale_path_prefix: Option<&str>,
    query_params: &std::collections::HashMap<String, String>,
    policy: Option<&rustok_api::SiteLocaleAdmission>,
) -> String {
    if locale_path_prefix.is_none()
        && let Some(mode) = locale_urls::current().filter(|mode| mode.bare)
    {
        return mode.locale;
    }
    let preference = locale_path_prefix
        .and_then(normalize_storefront_locale)
        .or_else(|| {
            query_params
                .get("lang")
                .and_then(|value| normalize_storefront_locale(value))
        });
    if let Some(policy) = policy {
        rustok_api::SiteLocaleAdmission::resolve(
            Some(policy),
            preference.as_deref(),
            None,
            DEFAULT_STOREFRONT_LOCALE,
        )
    } else {
        preference.unwrap_or_else(|| DEFAULT_STOREFRONT_LOCALE.to_string())
    }
}

/// A locale path segment is a route selector, not an optional preference.
/// Invalid selectors must not mount Home or a module under a different locale.
#[cfg(feature = "ssr")]
fn resolve_localized_storefront_route(
    path_locale: &str,
    query_params: &std::collections::HashMap<String, String>,
    policy: Option<&rustok_api::SiteLocaleAdmission>,
    csp_nonce: Option<&CspNonce>,
) -> Result<String, Response> {
    if matches!(path_locale, "modules" | "messages")
        || normalize_storefront_locale(path_locale).is_none()
    {
        let locale = resolve_storefront_locale(None, query_params, policy);
        return Err(module_route_not_found(&locale, csp_nonce));
    }
    Ok(resolve_storefront_locale(
        Some(path_locale),
        query_params,
        policy,
    ))
}

#[cfg(feature = "ssr")]
fn storefront_query_rejection(query: &str) -> Option<Response> {
    rustok_ui_core::decode_single_value_ui_query(query)
        .err()
        .map(|_| {
            private_status_response(
                StatusCode::BAD_REQUEST,
                "Query selectors must be unique and bounded",
            )
        })
}

/// Reject malformed selectors before any document authentication or refresh
/// exchange. Public resource routes share the same existing query contract.
#[cfg(feature = "ssr")]
async fn admit_storefront_query(request: Request, next: Next) -> Response {
    if let Some(response) = storefront_query_rejection(request.uri().query().unwrap_or_default()) {
        return response;
    }
    next.run(request).await
}

#[cfg(feature = "ssr")]
async fn provide_leptos_request_context(
    State(runtime): State<rustok_api::HostRuntimeContext>,
    request: Request,
    next: Next,
) -> Response {
    let (request, parts) = leptos_axum::generate_request_and_parts(request);
    let tenant = parts
        .extensions
        .get::<rustok_api::TenantContextExtension>()
        .map(|tenant| tenant.0.clone());
    let snapshot = parts
        .extensions
        .get::<ServerAuthSnapshot>()
        .cloned()
        .unwrap_or_default();
    let owner = Owner::new();
    let future = owner.with(|| {
        provide_context(runtime);
        provide_server_auth_snapshot(snapshot);
        if let Some(tenant) = tenant {
            provide_context(tenant);
        }
        provide_context(parts);
        provide_context(leptos_axum::ResponseOptions::default());
        leptos::reactive::computed::ScopedFuture::new(next.run(request))
    });
    future.await
}

/// Only document routes consume the refresh cookie. The outer tenant
/// resolver remains authoritative; a missing tenant cannot use cookie scope.
#[cfg(feature = "ssr")]
async fn verify_storefront_snapshot(mut request: Request, next: Next) -> Response {
    use axum::http::header;
    let navigation = is_document_navigation(request.method(), request.headers());
    let private = request.headers().contains_key(header::COOKIE)
        || request.headers().contains_key(header::AUTHORIZATION)
        || !navigation;
    let tenant = request
        .extensions()
        .get::<rustok_api::TenantContextExtension>()
        .map(|tenant| tenant.0.clone());
    let (snapshot, cookie) = if navigation {
        if let Some(tenant) = tenant {
            let id = tenant.id.to_string();
            verified_snapshot_from_headers(
                request.headers(),
                SnapshotTenant::RequestScoped {
                    slug: tenant.slug.as_str(),
                    id: id.as_str(),
                },
            )
            .await
        } else {
            (ServerAuthSnapshot::default(), None)
        }
    } else {
        (ServerAuthSnapshot::default(), None)
    };
    request.extensions_mut().insert(snapshot);
    if private {
        request.headers_mut().remove(IF_NONE_MATCH);
        request.headers_mut().remove(header::IF_MODIFIED_SINCE);
    }
    let mut response = next.run(request).await;
    response.headers_mut().append(
        header::VARY,
        // The same URL is admitted differently for navigation and speculative traffic.
        HeaderValue::from_static(
            "Cookie, Authorization, Accept, Sec-Fetch-Mode, Sec-Fetch-Dest, Purpose, Sec-Purpose",
        ),
    );
    if private {
        mark_private(&mut response);
    }
    apply_snapshot_cookie(&mut response, cookie);
    response
}

#[cfg(feature = "ssr")]
async fn app_css_handler() -> impl axum::response::IntoResponse {
    const APP_CSS: &str = include_str!("../static/app.css");
    (
        [(axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8")],
        APP_CSS,
    )
}

#[cfg(feature = "ssr")]
async fn product_catalog_handler(headers: axum::http::HeaderMap) -> axum::response::Response {
    rustok_web::embedded_asset_response(
        &headers,
        rustok_product_storefront::PRODUCT_CATALOG_BOOTSTRAP,
        "text/javascript; charset=utf-8",
        "public, max-age=0, must-revalidate",
        "static Product catalog asset",
    )
}

#[cfg(feature = "ssr")]
async fn product_detail_handler(headers: axum::http::HeaderMap) -> axum::response::Response {
    rustok_web::embedded_asset_response(
        &headers,
        rustok_product_storefront::PRODUCT_DETAIL_BOOTSTRAP,
        "text/javascript; charset=utf-8",
        "public, max-age=0, must-revalidate",
        "static Product detail asset",
    )
}

#[cfg(all(feature = "ssr", feature = "ui-blog"))]
type BlogFeedContext = Result<
    (
        rustok_api::bound_table::RequestStorage,
        rustok_api::RequestContext,
    ),
    Response,
>;

#[cfg(all(feature = "ssr", feature = "ui-blog"))]
fn with_blog_feed_routes(router: Router, runtime: &rustok_api::HostRuntimeContext) -> Router {
    let rss_runtime = runtime.clone();
    let localized_rss_runtime = runtime.clone();
    router
        .route(
            "/blog/feed.xml",
            get(
                move |admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                      context: BlogFeedContext| {
                    let runtime = rss_runtime.clone();
                    async move {
                        let locale = resolve_storefront_locale(
                            None,
                            &std::collections::HashMap::new(),
                            admission.as_ref().map(|Extension(policy)| policy),
                        );
                        render_blog_feed_response(runtime, locale, context).await
                    }
                },
            ),
        )
        .route(
            "/{locale}/blog/feed.xml",
            get(
                move |Path(locale_prefix): Path<String>,
                      admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                      context: BlogFeedContext| {
                    let runtime = localized_rss_runtime.clone();
                    async move {
                        let locale = resolve_storefront_locale(
                            Some(locale_prefix.as_str()),
                            &std::collections::HashMap::new(),
                            admission.as_ref().map(|Extension(policy)| policy),
                        );
                        render_blog_feed_response(runtime, locale, context).await
                    }
                },
            ),
        )
}

#[cfg(all(feature = "ssr", feature = "ui-blog"))]
async fn render_blog_feed_response(
    runtime: rustok_api::HostRuntimeContext,
    locale: String,
    context: BlogFeedContext,
) -> Response {
    let feed = match context {
        Ok((binding, request)) => {
            rustok_blog_storefront::render_rss_feed(&runtime, &locale, &binding, &request).await
        }
        Err(_) => Err("Blog request context is unavailable"),
    };
    match feed {
        Ok(xml) => (
            [
                (
                    axum::http::header::CONTENT_TYPE,
                    "application/rss+xml; charset=utf-8",
                ),
                (CACHE_CONTROL, "no-store"),
            ],
            xml,
        )
            .into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(CACHE_CONTROL, "no-store")],
            "Blog RSS is temporarily unavailable",
        )
            .into_response(),
    }
}

#[cfg(all(feature = "ssr", feature = "ui-forum"))]
fn with_forum_routes(router: Router) -> Router {
    router
        .route(
            "/forum/c/{slug}",
            get(
                |Path(slug): Path<String>,
                 original_uri: axum::extract::OriginalUri,
                 nonce: Option<Extension<CspNonce>>,
                 axum::extract::Query(query): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let Some(mode) = locale_urls::current().filter(|mode| mode.bare) else {
                        return module_route_not_found(DEFAULT_STOREFRONT_LOCALE, nonce);
                    };
                    let locale = mode.locale;
                    forum_category_route::render_forum_category_route_response(
                        format!("/{locale}{}", original_uri.0.path()),
                        locale.clone(),
                        locale,
                        slug,
                        query,
                        nonce,
                    )
                    .await
                },
            ),
        )
        .route(
            "/forum/t/{short_id}/{slug}",
            get(
                |Path((short_id, slug)): Path<(String, String)>,
                 original_uri: axum::extract::OriginalUri,
                 nonce: Option<Extension<CspNonce>>,
                 axum::extract::Query(query): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let Some(mode) = locale_urls::current().filter(|mode| mode.bare) else {
                        return module_route_not_found(DEFAULT_STOREFRONT_LOCALE, nonce);
                    };
                    let locale = mode.locale;
                    forum_topic_route::render_forum_topic_route_response(
                        format!("/{locale}{}", original_uri.0.path()),
                        locale.clone(),
                        locale,
                        short_id,
                        slug,
                        query,
                        nonce,
                    )
                    .await
                },
            ),
        )
        .route(
            "/{locale}/forum/c/{slug}",
            get(
                |Path((locale_path_prefix, slug)): Path<(String, String)>,
                 original_uri: axum::extract::OriginalUri,
                 nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let effective_locale = match resolve_localized_storefront_route(
                        locale_path_prefix.as_str(),
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                        nonce,
                    ) {
                        Ok(locale) => locale,
                        Err(response) => return response,
                    };
                    forum_category_route::render_forum_category_route_response(
                        original_uri.0.path().to_string(),
                        locale_path_prefix,
                        effective_locale,
                        slug,
                        params,
                        nonce,
                    )
                    .await
                },
            ),
        )
        .route(
            "/{locale}/forum/t/{short_id}/{slug}",
            get(
                |Path((locale_path_prefix, short_id, slug)): Path<(String, String, String)>,
                 original_uri: axum::extract::OriginalUri,
                 nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let effective_locale = match resolve_localized_storefront_route(
                        locale_path_prefix.as_str(),
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                        nonce,
                    ) {
                        Ok(locale) => locale,
                        Err(response) => return response,
                    };
                    forum_topic_route::render_forum_topic_route_response(
                        original_uri.0.path().to_string(),
                        locale_path_prefix,
                        effective_locale,
                        short_id,
                        slug,
                        params,
                        nonce,
                    )
                    .await
                },
            ),
        )
}

#[cfg(feature = "ssr")]
pub fn router(runtime: rustok_api::HostRuntimeContext) -> Router {
    if let Err(error) = any_spawner::Executor::init_tokio() {
        tracing::debug!(%error, "any_spawner executor already initialized");
    }
    let public_resources = Router::new()
        .route("/assets/app.css", get(app_css_handler))
        .route("/assets/product-detail.js", get(product_detail_handler))
        .route("/assets/product-catalog.js", get(product_catalog_handler));
    #[cfg(feature = "ui-blog")]
    let public_resources = with_blog_feed_routes(public_resources, &runtime);
    let public_resources = public_resources.layer(from_fn_with_state(
        runtime.clone(),
        provide_leptos_request_context,
    ));
    let documents = Router::new()
        .route(
            "/",
            get(
                |nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let locale = resolve_storefront_locale(
                        None,
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                    );
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    render_shell_response(locale.as_str(), params, nonce).await
                },
            ),
        )
        .route(
            "/{locale}",
            get(
                |Path(locale_path_prefix): Path<String>,
                 nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    {
                        let policy = admission.as_ref().map(|Extension(policy)| policy);
                        let enabled_locale = normalize_storefront_locale(&locale_path_prefix)
                            .is_some_and(|locale| {
                                policy.is_some_and(|policy| {
                                    policy.enabled_locales().any(|enabled| enabled == locale)
                                })
                            });
                        if !enabled_locale {
                            if let Some(section) = section_routes::custom_index_response(
                                None,
                                &locale_path_prefix,
                                policy,
                                nonce,
                                &params,
                            )
                            .await
                            {
                                return section;
                            }
                            #[cfg(feature = "ui-commerce")]
                            if let Some(shop) = shop_document_response(
                                None,
                                &locale_path_prefix,
                                policy,
                                nonce,
                                params.clone(),
                            )
                            .await
                            {
                                return shop;
                            }
                        }
                    }
                    let locale = match resolve_localized_storefront_route(
                        locale_path_prefix.as_str(),
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                        nonce,
                    ) {
                        Ok(locale) => locale,
                        Err(response) => return response,
                    };
                    render_shell_response(locale.as_str(), params, nonce).await
                },
            ),
        );
    let documents = with_section_routes(documents);
    #[cfg(feature = "ui-forum")]
    let documents = with_forum_routes(documents);
    let documents = documents
        .route(
            "/modules/{route_segment}",
            get(
                |Path(route_segment): Path<String>,
                 headers: HeaderMap,
                 nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let locale = resolve_storefront_locale(
                        None,
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                    );
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let if_none_match = headers
                        .get(IF_NONE_MATCH)
                        .and_then(|value| value.to_str().ok());
                    render_module_page_response(
                        locale.as_str(),
                        route_segment.as_str(),
                        params,
                        None,
                        nonce,
                        if_none_match,
                    )
                    .await
                },
            ),
        )
        .route(
            "/{locale}/modules/{route_segment}",
            get(
                |Path((locale_path_prefix, route_segment)): Path<(String, String)>,
                 headers: HeaderMap,
                 nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let locale = match resolve_localized_storefront_route(
                        locale_path_prefix.as_str(),
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                        nonce,
                    ) {
                        Ok(locale) => locale,
                        Err(response) => return response,
                    };
                    let if_none_match = headers
                        .get(IF_NONE_MATCH)
                        .and_then(|value| value.to_str().ok());
                    render_module_page_response(
                        locale.as_str(),
                        route_segment.as_str(),
                        params,
                        Some(locale_path_prefix.as_str()),
                        nonce,
                        if_none_match,
                    )
                    .await
                },
            ),
        )
        .route(
            "/messages",
            get(
                |headers: HeaderMap,
                 nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let locale = resolve_storefront_locale(
                        None,
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                    );
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let if_none_match = headers
                        .get(IF_NONE_MATCH)
                        .and_then(|value| value.to_str().ok());
                    render_module_page_response(
                        locale.as_str(),
                        "messages",
                        params,
                        None,
                        nonce,
                        if_none_match,
                    )
                    .await
                },
            ),
        )
        .route(
            "/{locale}/messages",
            get(
                |Path(locale_path_prefix): Path<String>,
                 headers: HeaderMap,
                 nonce: Option<Extension<CspNonce>>,
                 admission: Option<Extension<rustok_api::SiteLocaleAdmission>>,
                 axum::extract::Query(params): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let nonce = nonce.as_ref().map(|Extension(value)| value);
                    let locale = match resolve_localized_storefront_route(
                        locale_path_prefix.as_str(),
                        &params,
                        admission.as_ref().map(|Extension(policy)| policy),
                        nonce,
                    ) {
                        Ok(locale) => locale,
                        Err(response) => return response,
                    };
                    let if_none_match = headers
                        .get(IF_NONE_MATCH)
                        .and_then(|value| value.to_str().ok());
                    render_module_page_response(
                        locale.as_str(),
                        "messages",
                        params,
                        Some(locale_path_prefix.as_str()),
                        nonce,
                        if_none_match,
                    )
                    .await
                },
            ),
        )
        .layer(from_fn_with_state(
            runtime.clone(),
            provide_leptos_request_context,
        ))
        .layer(from_fn_with_state(runtime, locale_urls::apply))
        .layer(from_fn(verify_storefront_snapshot));
    let router = documents
        .merge(public_resources)
        .route_layer(from_fn(admit_storefront_query));
    #[cfg(feature = "product-buyer-assets")]
    let router = router.merge(product_buyer_assets::router());
    router
}

#[cfg(all(
    test,
    any(
        feature = "ssr",
        not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
    )
))]
mod contract_tests;

#[cfg(feature = "ssr")]
#[cfg(test)]
mod tests {
    use super::{
        ResolvedSeoPageContext, apply_composition_headers, build_seo_head,
        canonical_composition_response, normalize_storefront_locale,
        not_modified_composition_response, pages_route_response_from_decision,
        policy_document_response, render_module_page_with_modules, render_shell_with_modules,
        resolve_storefront_locale, storefront_html_response,
    };
    use axum::http::{
        StatusCode,
        header::{CACHE_CONTROL, ETAG, LOCATION},
    };
    use axum::response::IntoResponse;
    use rustok_pages_storefront::{StorefrontPageRouteDecision, StorefrontPageRouteDisposition};
    use rustok_web::CspNonce;
    use std::collections::HashMap;

    #[test]
    fn invalid_query_admission_is_private_and_never_produces_cookie_updates() {
        for query in [
            "quantity=1&quantity=2".to_string(),
            "quantity=1&%71uantity=2".to_string(),
            format!("q={}", "x".repeat(16 * 1024)),
        ] {
            let response = super::storefront_query_rejection(&query).unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
            assert!(
                !response
                    .headers()
                    .contains_key(axum::http::header::SET_COOKIE)
            );
        }
        assert!(super::storefront_query_rejection("").is_none());
        assert!(super::storefront_query_rejection("quantity=1&lang=ru").is_none());
    }

    #[test]
    fn document_escapes_locale_attribute_at_the_html_boundary() {
        let html = super::render_document(
            "en\" onload=\"injected",
            "Title",
            "",
            String::new(),
            None,
            &[],
        );
        assert!(html.contains("lang=\"en&quot; onload=&quot;injected\""));
        assert!(!html.contains("onload=\"injected\""));
    }

    #[test]
    fn document_bootstraps_respect_tenant_policy_build_features_and_nonce() {
        let nonce = CspNonce::generate();
        let markers = r#"<span data-rustok-cart-host="true"></span><section data-blog-comment-island="true"></section>"#;
        let blog_only = super::render_document(
            "en",
            "Title",
            "",
            markers.into(),
            Some(&nonce),
            &["blog".into()],
        );
        assert!(!blog_only.contains("/assets/product-buyer-bootstrap.js"));
        assert_eq!(
            blog_only.contains("/assets/blog-comment-bootstrap.js"),
            cfg!(feature = "blog-comment-assets")
        );
        let both = vec!["blog".into(), "cart".into(), "commerce".into()];
        let html = super::render_document("en", "Title", "", markers.into(), Some(&nonce), &both);
        assert_eq!(
            html.contains("/assets/product-buyer-bootstrap.js"),
            cfg!(feature = "product-buyer-assets")
        );
        assert_eq!(
            html.contains("/assets/blog-comment-bootstrap.js"),
            cfg!(feature = "blog-comment-assets") && !cfg!(feature = "product-buyer-assets")
        );
        assert_eq!(
            html.contains(r#"data-rustok-combined-islands="true""#),
            cfg!(all(
                feature = "blog-comment-assets",
                feature = "product-buyer-assets"
            ))
        );
        let no_nonce = super::render_document("en", "Title", "", markers.into(), None, &both);
        assert!(!no_nonce.contains("/assets/product-buyer-bootstrap.js"));
        assert!(!no_nonce.contains("/assets/blog-comment-bootstrap.js"));

        let catalog = r#"<section data-product-catalog-navigation="true"></section>"#;
        let product = ["product".into()];
        assert!(
            super::render_document("en", "Title", "", catalog.into(), Some(&nonce), &product)
                .contains("/assets/product-catalog.js")
        );
        assert!(
            !super::render_document("en", "Title", "", catalog.into(), Some(&nonce), &[])
                .contains("/assets/product-catalog.js")
        );
        assert!(
            !super::render_document("en", "Title", "", catalog.into(), None, &product)
                .contains("/assets/product-catalog.js")
        );
        assert!(
            !super::render_document(
                "en",
                "Title",
                "",
                "<section></section>".into(),
                Some(&nonce),
                &product
            )
            .contains("/assets/product-catalog.js")
        );

        let gallery = r#"<div data-product-gallery="true"></div>"#;
        let product = ["product".into()];
        let gallery_html =
            super::render_document("en", "Title", "", gallery.into(), Some(&nonce), &product);
        assert!(gallery_html.contains("/assets/product-detail.js"));
        let share = r#"<div data-product-share="true"></div>"#;
        let share_html =
            super::render_document("en", "Title", "", share.into(), Some(&nonce), &product);
        assert!(share_html.contains("/assets/product-detail.js"));
        let tabs = r#"<div data-product-detail-tabs="true"></div>"#;
        let tab_html =
            super::render_document("en", "Title", "", tabs.into(), Some(&nonce), &product);
        assert!(tab_html.contains("/assets/product-detail.js"));
        assert!(!tab_html.contains("/assets/product-buyer-bootstrap.js"));
        assert!(
            !super::render_document("en", "Title", "", tabs.into(), None, &product)
                .contains("/assets/product-detail.js")
        );
        assert!(!share_html.contains("/assets/product-buyer-bootstrap.js"));
        assert!(!gallery_html.contains("/assets/product-buyer-bootstrap.js"));
        assert!(
            !super::render_document("en", "Title", "", gallery.into(), Some(&nonce), &[])
                .contains("/assets/product-detail.js")
        );
        assert!(
            !super::render_document("en", "Title", "", gallery.into(), None, &product)
                .contains("/assets/product-detail.js")
        );
    }

    #[test]
    fn module_route_admission_distinguishes_missing_disabled_and_enabled_pages() {
        use crate::modules::{StorefrontPageLookup, StorefrontPageRegistration, register_page};
        use leptos::prelude::*;
        register_page(StorefrontPageRegistration {
            module_slug: "host-admission-test",
            route_segment: "host-admission-test",
            title: "Admission test",
            full_width: false,
            render: || ().into_any(),
        });
        assert!(matches!(
            super::module_route_lookup("host-admission-test", &[]),
            StorefrontPageLookup::Disabled
        ));
        assert!(matches!(
            super::module_route_lookup("host-admission-test", &["host-admission-test".into()]),
            StorefrontPageLookup::Found(_)
        ));
        assert!(matches!(
            super::module_route_lookup("missing-host-admission-test", &[]),
            StorefrontPageLookup::Missing
        ));
    }

    #[tokio::test]
    async fn absent_module_document_is_private_localized_404_without_indexing() {
        let response = super::module_route_not_found("ru", None);
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        assert_eq!(response.headers()["x-robots-tag"], "noindex");
        assert!(!response.headers().contains_key(ETAG));
        let body = axum::body::to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap();
        let html = std::str::from_utf8(&body).unwrap();
        assert!(html.contains("Страница не найдена"));
        assert!(!html.contains("rustok-enabled-modules"));
    }

    #[test]
    fn missing_route_requires_a_confirmed_alias_decision() {
        use crate::shared::context::seo_page_context::ResolvedSeoRedirectDecision;
        use leptos::prelude::ServerFnError;

        let failure = super::unregistered_route_response(
            "en",
            None,
            Err(ServerFnError::new("internal reader failure").into()),
        );
        assert_eq!(failure.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(failure.headers()[CACHE_CONTROL], "private, no-store");
        assert!(!failure.headers().contains_key(LOCATION));

        for result in [None, Some(ResolvedSeoPageContext::default())] {
            let missing = super::unregistered_route_response("en", None, Ok(result));
            assert_eq!(missing.status(), StatusCode::NOT_FOUND);
            assert_eq!(missing.headers()["x-robots-tag"], "noindex");
        }

        let mut resolved = ResolvedSeoPageContext::default();
        resolved.route.redirect = Some(ResolvedSeoRedirectDecision {
            target_url: "/en/modules/blog".into(),
            status_code: 308,
        });
        let redirect = super::unregistered_route_response("en", None, Ok(Some(resolved)));
        assert_eq!(redirect.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(redirect.headers()[LOCATION], "/en/modules/blog");
        assert_eq!(redirect.headers()[CACHE_CONTROL], "private, no-store");
    }

    #[tokio::test]
    async fn native_route_reads_reject_missing_request_tenant_before_runtime_access() {
        use crate::shared::context::{
            canonical_route::fetch_canonical_route_server,
            seo_page_context::fetch_seo_page_context_server,
        };
        use leptos::prelude::*;

        let owner = Owner::new();
        let future = owner.with(|| {
            let (parts, _) = axum::http::Request::new(()).into_parts();
            provide_context(parts);
            leptos::reactive::computed::ScopedFuture::new(async {
                assert!(
                    fetch_canonical_route_server("en".into(), "/modules/blog".into())
                        .await
                        .is_err()
                );
                assert!(
                    fetch_seo_page_context_server("en".into(), "/modules/blog".into())
                        .await
                        .is_err()
                );
            })
        });
        future.await;
    }

    fn route_decision(disposition: StorefrontPageRouteDisposition) -> StorefrontPageRouteDecision {
        StorefrontPageRouteDecision {
            disposition,
            canonical_path: Some("/en/modules/pages?slug=about".to_string()),
            canonical_slug: Some("about".to_string()),
            canonical_page_id: Some("00000000-0000-0000-0000-000000000000".to_string()),
            canonical_locale: Some("en".to_string()),
            channel_id: Some("00000000-0000-0000-0000-000000000001".to_string()),
        }
    }

    #[test]
    fn resolves_locale_from_path_before_legacy_lang_query() {
        let params = HashMap::from([("lang".to_string(), "en".to_string())]);

        let locale = resolve_storefront_locale(Some("ru"), &params, None);

        assert_eq!(locale, "ru");
    }

    #[test]
    fn resolves_locale_from_legacy_lang_query_when_path_is_absent() {
        let params = HashMap::from([("lang".to_string(), "ru-ru".to_string())]);

        let locale = resolve_storefront_locale(None, &params, None);

        assert_eq!(locale, "ru-RU");
    }

    #[test]
    fn falls_back_to_default_locale_for_invalid_values() {
        let params = HashMap::from([("lang".to_string(), "***".to_string())]);

        let locale = resolve_storefront_locale(Some(""), &params, None);

        assert_eq!(locale, "en");
    }

    #[test]
    fn sole_site_locale_applies_to_unprefixed_and_disabled_routes() {
        let policy = rustok_api::SiteLocaleAdmission::new(["fr"], "fr".into());
        let params = HashMap::from([("lang".into(), "ru".into())]);
        assert_eq!(
            resolve_storefront_locale(None, &HashMap::new(), Some(&policy)),
            "fr"
        );
        assert_eq!(
            resolve_storefront_locale(None, &params, Some(&policy)),
            "fr"
        );
        assert_eq!(
            resolve_storefront_locale(Some("en"), &params, Some(&policy)),
            "fr"
        );

        let bilingual = rustok_api::SiteLocaleAdmission::new(["en", "fr"], "fr".into());
        assert_eq!(
            resolve_storefront_locale(Some("en"), &params, Some(&bilingual)),
            "en"
        );
    }

    #[test]
    fn invalid_locale_path_is_a_private_noindex_404_not_a_home_fallback() {
        let params = HashMap::from([("lang".to_string(), "ru".to_string())]);
        for path in ["12", "***", "modules", "messages"] {
            let response = super::resolve_localized_storefront_route(path, &params, None, None)
                .expect_err("invalid locale path must be rejected");
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(response.headers()["x-robots-tag"], "noindex");
            assert!(
                response.headers()["cache-control"]
                    .to_str()
                    .unwrap()
                    .contains("no-store")
            );
        }
    }

    #[test]
    fn valid_locale_path_preserves_tenant_locale_admission() {
        let params = HashMap::from([("lang".to_string(), "ru".to_string())]);
        let policy = rustok_api::SiteLocaleAdmission::new(["fr"], "fr".into());
        assert_eq!(
            super::resolve_localized_storefront_route("en", &params, Some(&policy), None).unwrap(),
            "fr"
        );
        assert_eq!(
            super::resolve_localized_storefront_route("zh-hant", &params, None, None).unwrap(),
            "zh-Hant"
        );
    }

    #[test]
    fn normalizes_storefront_locale_tags() {
        assert_eq!(
            normalize_storefront_locale("ru-ru").as_deref(),
            Some("ru-RU")
        );
        assert_eq!(
            normalize_storefront_locale("en_us").as_deref(),
            Some("en-US")
        );
    }

    #[test]
    fn exact_localized_canonical_page_route_continues_ssr() {
        let decision = route_decision(StorefrontPageRouteDisposition::Canonical);
        assert!(pages_route_response_from_decision("en", Some("en"), "about", &decision).is_none());
    }

    #[test]
    fn legacy_or_noncanonical_page_route_redirects_privately() {
        let decision = route_decision(StorefrontPageRouteDisposition::Canonical);
        let response = pages_route_response_from_decision("en", None, "About", &decision)
            .expect("legacy route must redirect");

        assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/en/modules/pages?slug=about")
        );
        assert_eq!(
            response
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("private, no-store")
        );
    }

    #[test]
    fn alias_gone_missing_and_conflict_stop_before_ssr() {
        for (disposition, status) in [
            (
                StorefrontPageRouteDisposition::Redirect,
                StatusCode::PERMANENT_REDIRECT,
            ),
            (StorefrontPageRouteDisposition::Gone, StatusCode::GONE),
            (
                StorefrontPageRouteDisposition::NotFound,
                StatusCode::NOT_FOUND,
            ),
            (
                StorefrontPageRouteDisposition::Conflict,
                StatusCode::CONFLICT,
            ),
        ] {
            let decision = route_decision(disposition);
            let response =
                pages_route_response_from_decision("en", Some("en"), "historical", &decision)
                    .expect("terminal route decision must return a response");
            assert_eq!(response.status(), status);
            assert_eq!(
                response
                    .headers()
                    .get(CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some("private, no-store")
            );
        }
    }

    #[test]
    fn storefront_redirects_preserve_status_and_never_allow_caching() {
        for (code, status) in [
            (Some(301), StatusCode::MOVED_PERMANENTLY),
            (Some(302), StatusCode::FOUND),
            (Some(307), StatusCode::TEMPORARY_REDIRECT),
            (Some(308), StatusCode::PERMANENT_REDIRECT),
            (None, StatusCode::PERMANENT_REDIRECT),
        ] {
            let response = super::redirect_response("/en/modules/blog", code);
            assert_eq!(response.status(), status);
            assert_eq!(response.headers()[LOCATION], "/en/modules/blog");
            assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        }
        for (location, code) in [("", Some(308)), ("/bad\r\n", Some(301)), ("/ok", Some(200))] {
            let response = super::redirect_response(location, code);
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(!response.headers().contains_key(LOCATION));
            assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        }
    }

    #[test]
    fn generic_storefront_documents_without_nonce_are_not_cacheable() {
        let response = storefront_html_response("<html></html>".into());
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        assert!(!response.headers().contains_key(ETAG));
    }

    #[test]
    fn canonical_composition_responses_use_private_revalidation_etags() {
        let etag = "\"pages_storefront_composition_v1-deadbeef\"";
        let mut ok = StatusCode::OK.into_response();
        apply_composition_headers(&mut ok, etag);
        assert_eq!(
            ok.headers().get(ETAG).and_then(|value| value.to_str().ok()),
            Some(etag)
        );
        assert_eq!(
            ok.headers()
                .get(CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("private, no-cache")
        );

        let not_modified = not_modified_composition_response(etag);
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(
            not_modified
                .headers()
                .get(ETAG)
                .and_then(|value| value.to_str().ok()),
            Some(etag)
        );
    }

    fn opening_tag<'a>(html: &'a str, marker: &str) -> &'a str {
        let at = html.find(marker).expect("element marker");
        let start = html[..at].rfind('<').expect("element start");
        let end = at + html[at..].find('>').expect("element end");
        &html[start..=end]
    }

    fn assert_landing_nonce(html: &str, nonce: &CspNonce) {
        let expected = format!("nonce=\"{}\"", nonce.as_str());
        for marker in [
            "data-fly-project-styles=\"true\"",
            "data-fly-actions=\"true\"",
            "data-fly-storefront-bridge=\"true\"",
        ] {
            assert!(opening_tag(html, marker).contains(&expected), "{marker}");
        }
    }

    #[tokio::test]
    async fn storefront_render_children_can_read_request_auth_context_without_serializing_credentials()
     {
        use crate::modules::{StorefrontComponentRegistration, StorefrontSlot, register_component};
        use leptos::prelude::*;
        use rustok_auth_ui::{
            model::{AuthSession, AuthUser},
            ui::leptos::{AuthContext, ServerAuthSnapshot, provide_server_auth_snapshot},
        };

        fn render_identity() -> AnyView {
            let auth = expect_context::<AuthContext>();
            let user = auth
                .user()
                .get_untracked()
                .map(|user| user.id)
                .unwrap_or_else(|| "guest".to_owned());
            view! { <span data-test-auth=user>"Identity"</span> }.into_any()
        }
        register_component(StorefrontComponentRegistration {
            id: "auth-snapshot-test",
            module_slug: Some("auth-snapshot-test"),
            slot: StorefrontSlot::HomeBeforeFooter,
            order: 1,
            render: render_identity,
        });
        let owner = Owner::new();
        let html = owner
            .with(|| {
                provide_server_auth_snapshot(ServerAuthSnapshot {
                    session: Some(AuthSession {
                        token: "SSR-test-secret-access".into(),
                        expires_at: i64::MAX,
                        tenant: "shop".into(),
                    }),
                    user: Some(AuthUser {
                        id: "verified-buyer".into(),
                        email: "buyer@example.test".into(),
                        name: None,
                        role: "customer".into(),
                        email_verification_required: false,
                        permissions: vec![],
                    }),
                });
                leptos::reactive::computed::ScopedFuture::new(render_shell_with_modules(
                    "en",
                    HashMap::new(),
                    vec!["auth-snapshot-test".into()],
                    None,
                ))
            })
            .await;
        assert!(html.contains("data-test-auth=\"verified-buyer\""));
        assert!(!html.contains("SSR-test-secret-access"));
        let guest = render_shell_with_modules(
            "en",
            HashMap::new(),
            vec!["auth-snapshot-test".into()],
            None,
        )
        .await;
        assert!(guest.contains("data-test-auth=\"guest\""));
    }

    #[tokio::test]
    async fn home_without_owner_modules_does_not_fabricate_catalog_or_status() {
        let html = render_shell_with_modules("en", HashMap::new(), Vec::new(), None).await;
        for fake in [
            "RusTok Pro Sound",
            "50k+",
            "All Systems Operational",
            "0 pending / synced",
            "Subscribe",
            "images.unsplash.com",
            "href=\"#catalog\"",
        ] {
            assert!(!html.contains(fake), "{fake}");
        }
        assert!(html.contains("RusToK Storefront"));
    }

    #[tokio::test]
    async fn assigned_home_keeps_the_shell_and_uses_published_metadata_once() {
        let nonce = CspNonce::generate();
        let home = rustok_pages_storefront::PublishedStorefrontHome {
            title: Some("Spring <Store>".into()),
            description: Some("Offers \"today\"".into()),
            landing: rustok_pages_storefront::PublishedLanding {
                locale: "en".into(),
                html: concat!(
                    "<h1>Published storefront home</h1><button data-fly-action='{}'>Go</button>",
                    r#"<a href="/en/modules/blog">Read the blog</a>"#,
                    r#"<a href="/en/modules/forum">Visit the forum</a>"#,
                )
                .into(),
                css: "h1 { color: red; }".into(),
                artifact_hash: "fixture".into(),
            },
        };
        let html = super::render_shell_document(
            "ru",
            HashMap::new(),
            vec!["pages".into()],
            Some(&nonce),
            Some(home),
        )
        .await;
        assert!(html.contains(r#"<html lang="ru">"#));
        assert!(html.contains("<title>Spring &lt;Store&gt;</title>"));
        assert!(html.contains(r#"<meta name="description" content="Offers &quot;today&quot;" />"#));
        assert!(html.contains("<header") && html.contains("<footer"));
        assert!(html.contains(r#"data-rustok-cart-host="true""#));
        assert!(html.contains("<h1>Published storefront home</h1>"));
        assert!(html.contains(r#"href="/en/modules/blog""#));
        assert!(html.contains(r#"href="/en/modules/forum""#));
        assert_eq!(html.matches(r#"data-fly-page-body="true""#).count(), 1);
        assert!(opening_tag(&html, r#"data-fly-page-body="true""#).contains(r#"lang="en""#));
        assert_landing_nonce(&html, &nonce);
        let response = storefront_html_response(html);
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        assert!(response.headers().get(ETAG).is_none());
    }

    #[tokio::test]
    async fn home_slot_receives_the_request_nonce_and_is_not_cached() {
        use crate::modules::{StorefrontComponentRegistration, StorefrontSlot, register_component};
        use leptos::prelude::*;

        fn render_landing() -> AnyView {
            leptos::view! {
                <rustok_page_builder_storefront::StaticLandingStorefront
                    html="<button data-fly-action='{}'>Go</button><script data-untrusted=\"true\">window.bad=true</script>".to_string()
                    css=".card { color: red; }".to_string()
                />
            }
            .into_any()
        }
        // This test-only registration is visible only to its unique, explicitly enabled slug.
        register_component(StorefrontComponentRegistration {
            id: "nonce-test-landing",
            module_slug: Some("nonce-test-landing"),
            slot: StorefrontSlot::HomeBeforeFooter,
            order: 1,
            render: render_landing,
        });
        let nonce = CspNonce::generate();
        let html = render_shell_with_modules(
            "en",
            HashMap::new(),
            vec!["nonce-test-landing".to_string()],
            Some(&nonce),
        )
        .await;
        assert_landing_nonce(&html, &nonce);
        assert!(!opening_tag(&html, "data-untrusted=\"true\"").contains("nonce="));
        let response = storefront_html_response(html);
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        assert!(response.headers().get(ETAG).is_none());
    }

    #[tokio::test]
    async fn module_landing_receives_the_request_nonce_and_is_not_cached() {
        use crate::modules::{StorefrontPageRegistration, register_page};
        use leptos::prelude::*;
        use serde_json::json;

        fn render_landing() -> AnyView {
            let project = json!({
                "pages": [{
                    "id": "home",
                    "component": {
                        "id": "root",
                        "type": "wrapper",
                        "components": [{
                            "id": "btn",
                            "type": "button",
                            "content": "Toggle",
                            "flyAction": {"kind": "toggle_visibility", "target_id": "panel"}
                        }, {
                            "id": "panel",
                            "type": "section",
                            "content": "Panel"
                        }]
                    }
                }]
            });
            leptos::view! {
                <rustok_page_builder_storefront::PageBuilderStorefront project_data=project />
            }
            .into_any()
        }
        register_page(StorefrontPageRegistration {
            module_slug: "nonce-test-module",
            route_segment: "nonce-test-module",
            title: "Nonce test",
            full_width: true,
            render: render_landing,
        });
        let nonce = CspNonce::generate();
        let html = render_module_page_with_modules(
            "ru",
            "nonce-test-module",
            HashMap::new(),
            None,
            Some(&nonce),
            None,
            vec!["nonce-test-module".to_string()],
            None,
        )
        .await;
        assert!(!html.contains("data-render-error=\"true\""));
        assert_landing_nonce(&html, &nonce);
        assert!(html.contains("Ссылка для покупки неполна"));
        let response = storefront_html_response(html);
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        assert!(response.headers().get(ETAG).is_none());
    }

    #[tokio::test]
    async fn policy_failure_is_localized_non_cacheable_503_without_fabricated_projection() {
        let response = policy_document_response(Err(()), "ru", None);
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
        assert!(response.headers().get(ETAG).is_none());
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("policy error document");
        let html = String::from_utf8(body.to_vec()).expect("UTF-8 document");
        assert!(html.contains("Не удалось проверить доступность модулей"));
        assert!(html.contains("Повторить"));
        assert!(html.contains("href=\"\""));
        assert!(!html.contains("rustok-enabled-modules"));
        assert!(!html.contains("is not enabled for the current tenant"));
    }

    #[test]
    fn nonce_bearing_compositions_cannot_revalidate_or_be_cached() {
        let etag = "\"pages_storefront_composition_v1-deadbeef\"";
        let response = canonical_composition_response(
            "<html><script nonce=\"new-request\"></script></html>".to_string(),
            Some(etag.to_string()),
            Some(etag),
            true,
        );
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(ETAG).is_none());
        assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");

        let response = canonical_composition_response(
            "<html>static</html>".to_string(),
            Some(etag.to_string()),
            Some(etag),
            false,
        );
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(response.headers()[ETAG], etag);
    }

    #[test]
    fn nonces_only_trusted_structured_data_scripts() {
        let nonce = CspNonce::generate();
        let mut context = ResolvedSeoPageContext::default();
        context.document.structured_data_blocks = vec![
            crate::shared::context::seo_page_context::ResolvedSeoStructuredDataBlock {
                id: Some("prod".to_string()),
                schema_kind: "product".to_string(),
                schema_type: Some("Product".to_string()),
                kind: Some("Product".to_string()),
                source: "explicit".to_string(),
                payload: serde_json::json!({"@type": "Product", "name": "RusToK Item"}),
            },
        ];

        let rendered = build_seo_head(&context, Some(&nonce));

        assert!(
            rendered.contains(
                format!(
                    r#"<script nonce="{}" type="application/ld+json">"#,
                    nonce.as_str()
                )
                .as_str()
            )
        );
        assert!(rendered.contains(r#"{"@type":"Product","name":"RusToK Item"}"#));
    }

    #[test]
    fn build_seo_head_renders_all_meta_tags_and_contracts() {
        let mut context = ResolvedSeoPageContext::default();
        context.route.canonical_url = "https://example.com/item".to_string();
        context.route.alternates = vec![
            crate::shared::context::seo_page_context::ResolvedSeoAlternateLink {
                locale: "en-US".to_string(),
                href: "https://example.com/en/item".to_string(),
                x_default: false,
            },
        ];
        context.document.description = Some("Great item description".to_string());
        context.document.robots.index = true;
        context.document.robots.follow = false;
        context.document.open_graph = Some(
            crate::shared::context::seo_page_context::ResolvedSeoOpenGraph {
                title: Some("OG Title".to_string()),
                description: Some("OG Description".to_string()),
                kind: Some("article".to_string()),
                ..Default::default()
            },
        );
        context.document.twitter = Some(
            crate::shared::context::seo_page_context::ResolvedSeoTwitterCard {
                card: Some("summary_large_image".to_string()),
                title: Some("Twitter Title".to_string()),
                site: Some("@rustok".to_string()),
                ..Default::default()
            },
        );
        context.document.verification = Some(
            crate::shared::context::seo_page_context::ResolvedSeoVerification {
                google: vec!["google-token-123".to_string()],
                ..Default::default()
            },
        );
        context.document.meta_tags = vec![
            crate::shared::context::seo_page_context::ResolvedSeoMetaTag {
                name: Some("custom-meta".to_string()),
                property: None,
                http_equiv: None,
                content: "custom-value".to_string(),
            },
        ];

        let head = build_seo_head(&context, None);

        assert!(head.contains(r#"<meta name="description" content="Great item description" />"#));
        assert!(head.contains(r#"<link rel="canonical" href="https://example.com/item" />"#));
        assert!(head.contains(r#"<meta name="robots" content="index, nofollow" />"#));
        assert!(head.contains(
            r#"<link rel="alternate" hreflang="en-US" href="https://example.com/en/item" />"#
        ));
        assert!(head.contains(r#"<meta property="og:title" content="OG Title" />"#));
        assert!(head.contains(r#"<meta property="og:description" content="OG Description" />"#));
        assert!(head.contains(r#"<meta name="twitter:card" content="summary_large_image" />"#));
        assert!(head.contains(r#"<meta name="twitter:title" content="Twitter Title" />"#));
        assert!(head.contains(r#"<meta name="twitter:site" content="@rustok" />"#));
        assert!(
            head.contains(r#"<meta name="google-site-verification" content="google-token-123" />"#)
        );
        assert!(head.contains(r#"<meta name="custom-meta" content="custom-value" />"#));
    }
}
