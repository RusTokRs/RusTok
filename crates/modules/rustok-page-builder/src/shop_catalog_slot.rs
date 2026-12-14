//! Declarative Product catalog mount in a published Shop assignment.
//!
//! Fly preserves the inert marker as part of the reviewed, immutable artifact.
//! Only the storefront's admitted Shop renderer can provide the Product view;
//! the marker has no credentials, URL, catalog settings or execution authority.

pub const SHOP_CATALOG_SLOT_ATTRIBUTE: &str = "data-rustok-shop-catalog";
pub const SHOP_CATALOG_SLOT_VERSION: &str = "v1";

/// Cheap SSR guard, not HTML parsing or admission. The browser renderer must
/// still match the actual first empty div within its own published artifact.
pub fn may_contain_shop_catalog_slot(html: &str) -> bool {
    html.contains("data-rustok-shop-catalog=\"v1\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_prefilter_is_versioned() {
        assert!(may_contain_shop_catalog_slot(r#"<div id="catalog" data-rustok-shop-catalog="v1"></div>"#));
        assert!(!may_contain_shop_catalog_slot(r#"<div data-rustok-shop-catalog="v2"></div>"#));
        assert!(!may_contain_shop_catalog_slot(r#"<p>Shop catalog</p>"#));
    }
}
