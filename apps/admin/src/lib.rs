/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

#![recursion_limit = "512"]

pub mod app;
pub mod entities;
pub mod features;
pub mod i18n;
pub mod pages;
pub mod shared;
pub mod widgets;

pub use app::providers::locale::{
    AdminLocaleContext, AdminLocaleProvider, Locale, use_admin_locale,
};

#[cfg(feature = "ssr")]
pub use rustok_auth_admin::transport::native_server_adapter::CHANGE_PASSWORD_SERVER_FN_PATH;

#[cfg(test)]
mod contract_tests;

// cargo-leptos and the explicit embedded hydration host load the library,
// never the CSR executable. Refuse a document that was not rendered for it.
#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() -> Result<(), wasm_bindgen::JsValue> {
    use leptos::prelude::*;
    use wasm_bindgen::JsValue;

    console_error_panic_hook::set_once();
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| JsValue::from_str("Admin document unavailable"))?;
    let body = document
        .body()
        .ok_or_else(|| JsValue::from_str("Admin body unavailable"))?;
    let (login_document, protected_document) =
        match body.get_attribute("data-rustok-admin-hydrate").as_deref() {
            Some("login") => (true, false),
            Some("deferred") => (false, false),
            Some("protected") => (false, true),
            _ => return Err(JsValue::from_str("Admin hydration document required")),
        };
    if body.has_attribute("data-rustok-admin-started")
        || body.has_attribute("data-rustok-admin-hydrated")
    {
        return Err(JsValue::from_str("Admin document already hydrated"));
    }
    let script = document
        .query_selector("script[nonce]")?
        .ok_or_else(|| JsValue::from_str("Admin hydration nonce unavailable"))?;
    let nonce = web_sys::js_sys::Reflect::get(&script, &JsValue::from_str("nonce"))?
        .as_string()
        .and_then(|value| rustok_ui_core::UiCspNonce::new(&value))
        .ok_or_else(|| JsValue::from_str("Admin hydration nonce unavailable"))?;
    let locale = Locale::from_effective_locale(
        document
            .document_element()
            .and_then(|root| root.get_attribute("lang"))
            .as_deref(),
    );
    // Capture only the document-specific marker. The existing browser Auth
    // owner must verify the cookie independently before it can match.
    let document_binding = (!login_document)
        .then(|| body.get_attribute("data-rustok-admin-document-binding"))
        .flatten();
    let policy_binding = (!login_document)
        .then(|| body.get_attribute("data-rustok-admin-document-policy-binding"))
        .flatten();
    body.set_attribute("data-rustok-admin-started", "true")?;
    if protected_document {
        return crate::app::hydration::begin_protected_document(
            body,
            nonce,
            locale,
            document_binding,
            policy_binding,
        );
    }
    leptos::mount::hydrate_body(move || {
        provide_context(nonce);
        view! { <crate::app::hydration::HydrationApp login_document=login_document locale=locale document_binding=document_binding policy_binding=policy_binding/> }
    });
    body.set_attribute("data-rustok-admin-hydrated", "true")?;
    Ok(())
}
