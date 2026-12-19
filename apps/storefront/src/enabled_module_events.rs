//! Host projection updates for independently mounted client islands.

#[cfg(any(
    test,
    feature = "ssr",
    all(target_arch = "wasm32", feature = "product-buyer-island")
))]
use std::collections::BTreeSet;
use std::collections::HashSet;

#[cfg(target_arch = "wasm32")]
pub(crate) const MODULES_CHANGED: &str = "rustok:storefront:enabled-modules";

#[cfg(any(
    test,
    feature = "ssr",
    all(target_arch = "wasm32", feature = "product-buyer-island")
))]
fn parse_projection(content: &str) -> Option<BTreeSet<&str>> {
    if content.len() > 16 * 1024 {
        return None;
    }
    let mut modules = BTreeSet::new();
    for slug in content.split(',') {
        if !rustok_api::is_valid_module_slug(slug) || !modules.insert(slug) {
            return None;
        }
    }
    Some(modules)
}

#[cfg(any(
    test,
    feature = "ssr",
    all(target_arch = "wasm32", feature = "product-buyer-island")
))]
fn cart_owners_enabled(modules: &BTreeSet<&str>) -> bool {
    modules.contains("cart") && modules.contains("commerce")
}

/// A malformed or missing host projection never grants client Cart capability.
#[cfg(any(test, all(target_arch = "wasm32", feature = "product-buyer-island")))]
pub(crate) fn cart_available(content: &str) -> bool {
    parse_projection(content).is_some_and(|modules| cart_owners_enabled(&modules))
}

/// Select only browser surfaces needed by this document. The Cart host marker
/// alone is a composition anchor, not evidence that Commerce is enabled.
/// Product quote selection still needs the buyer controller without Cart writes.
#[cfg(any(test, feature = "ssr"))]
pub(crate) fn required_islands(enabled_modules: &[String], app_html: &str) -> (bool, bool) {
    // Validate individual slugs before joining so a malformed element cannot
    // manufacture multiple enabled modules through an embedded comma.
    if enabled_modules
        .iter()
        .any(|slug| !rustok_api::is_valid_module_slug(slug))
    {
        return (false, false);
    }
    let projection = enabled_modules.join(",");
    let Some(modules) = parse_projection(&projection) else {
        return (false, false);
    };
    let blog = modules.contains("blog") && app_html.contains(r#"data-blog-comment-island="true""#);
    let buyer = app_html.contains(r#"data-rustok-cart-host="true""#)
        && (cart_owners_enabled(&modules)
            || (modules.contains("product")
                && app_html.contains(r#"data-product-buyer-island="true""#)));
    (blog, buyer)
}

/// Called synchronously by the host context when its effective module snapshot is replaced.
/// The public list contains no credentials; server-side Cart admission is still authoritative.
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
    use super::{cart_available, required_islands};

    #[test]
    fn document_islands_follow_enabled_owners_and_actual_mounts() {
        let shell = r#"<span data-rustok-cart-host="true"></span>"#;
        let blog = r#"<section data-blog-comment-island="true"></section>"#;
        let product = r#"<section data-product-buyer-island="true"></section>"#;
        let check = |slugs: &[&str], html: &str| {
            required_islands(
                &slugs
                    .iter()
                    .map(|slug| slug.to_string())
                    .collect::<Vec<_>>(),
                html,
            )
        };

        assert_eq!(check(&["blog"], &format!("{shell}{blog}")), (true, false));
        assert_eq!(
            check(&["blog", "cart"], &format!("{shell}{blog}")),
            (true, false)
        );
        assert_eq!(
            check(&["blog", "commerce"], &format!("{shell}{blog}")),
            (true, false)
        );
        assert_eq!(
            check(&["blog", "cart", "commerce"], &format!("{shell}{blog}")),
            (true, true)
        );
        assert_eq!(check(&["cart", "commerce"], shell), (false, true));
        assert_eq!(
            check(&["product"], &format!("{shell}{product}")),
            (false, true)
        );
        assert_eq!(check(&["product"], shell), (false, false));
        assert_eq!(check(&["product"], product), (false, false));
        assert_eq!(check(&["cart", "commerce"], blog), (false, false));
        assert_eq!(
            check(
                &["blog", "cart", "cart", "commerce"],
                &format!("{shell}{blog}")
            ),
            (false, false)
        );
        assert_eq!(
            check(&["blog,cart,commerce"], &format!("{shell}{blog}")),
            (false, false)
        );
        assert_eq!(
            check(&[], &format!("{shell}{blog}{product}")),
            (false, false)
        );
    }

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
