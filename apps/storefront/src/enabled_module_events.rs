//! Host projection updates for independently mounted client islands.

#[cfg(any(test, all(target_arch = "wasm32", feature = "product-buyer-island")))]
use std::collections::BTreeSet;
#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
use std::collections::HashSet;

#[cfg(target_arch = "wasm32")]
pub(crate) const MODULES_CHANGED: &str = "rustok:storefront:enabled-modules";

/// A malformed or missing host projection never grants client Cart capability.
#[cfg(any(test, all(target_arch = "wasm32", feature = "product-buyer-island")))]
pub(crate) fn cart_available(content: &str) -> bool {
    if content.len() > 16 * 1024 {
        return false;
    }
    let mut modules = BTreeSet::new();
    for slug in content.split(',') {
        if !rustok_api::is_valid_module_slug(slug) || !modules.insert(slug) {
            return false;
        }
    }
    modules.contains("cart") && modules.contains("commerce")
}

/// Called synchronously by the host context when its effective module snapshot is replaced.
/// The public list contains no credentials; server-side Cart admission is still authoritative.
#[cfg(any(
    feature = "ssr",
    not(any(feature = "blog-comment-island", feature = "product-buyer-island"))
))]
pub(crate) fn publish(modules: &HashSet<String>) {
    #[cfg(target_arch = "wasm32")]
    {
        use leptos::wasm_bindgen::{JsCast, JsValue};
        let Some(window) = web_sys::window() else {
            return;
        };
        let mut modules = modules.iter().map(String::as_str).collect::<Vec<_>>();
        modules.sort_unstable();
        let value = modules.join(",");
        let stored = (|| {
            let document = window.document()?;
            let nodes = document
                .query_selector_all("meta[name='rustok-enabled-modules']")
                .ok()?;
            let meta = match nodes.length() {
                0 => {
                    let meta = document.create_element("meta").ok()?;
                    meta.set_attribute("name", "rustok-enabled-modules").ok()?;
                    meta.set_attribute("content", &value).ok()?;
                    let head = document.query_selector("head").ok()??;
                    head.append_child(&meta).ok()?;
                    return Some(());
                }
                1 => nodes.item(0)?.dyn_into::<web_sys::Element>().ok()?,
                // Ambiguous DOM projections must never grant a capability.
                _ => return None,
            };
            meta.set_attribute("content", &value).ok()?;
            Some(())
        })()
        .is_some();
        let init = web_sys::CustomEventInit::new();
        init.set_detail(&JsValue::from_str(if stored { &value } else { "" }));
        if let Ok(event) = web_sys::CustomEvent::new_with_event_init_dict(MODULES_CHANGED, &init) {
            drop(window.dispatch_event(&event));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = modules;
}

#[cfg(test)]
mod tests {
    use super::cart_available;

    #[test]
    fn cart_capability_needs_a_well_formed_host_projection_and_both_owners() {
        assert!(cart_available("cart,commerce,product"));
        assert!(!cart_available("cart,product"));
        assert!(!cart_available("commerce,product"));
        assert!(!cart_available("cart,commerce,cart"));
        assert!(!cart_available("cart,commerce,?"));
        assert!(!cart_available(""));
    }
}
