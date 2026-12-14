//! Declarative Product catalog mount in a published Shop assignment.
//!
//! Fly preserves the inert marker as part of the reviewed, immutable artifact.
//! Only the storefront's admitted Shop renderer can provide the Product view;
//! the marker has no credentials, URL, catalog settings or execution authority.

pub const SHOP_CATALOG_SLOT_ATTRIBUTE: &str = "data-rustok-shop-catalog";
pub const SHOP_CATALOG_SLOT_VERSION: &str = "v1";

/// Single authored node shared by the Pages starter and its editor palette.
pub fn shop_catalog_slot_component(id: Option<String>) -> fly::ComponentNode {
    fly::ComponentNode::Object(Box::new(fly::ComponentObject {
        id,
        component_type: Some("container".to_string()),
        tag_name: Some("div".to_string()),
        attributes: serde_json::Map::from_iter([(
            SHOP_CATALOG_SLOT_ATTRIBUTE.to_string(),
            serde_json::Value::String(SHOP_CATALOG_SLOT_VERSION.to_string()),
        )]),
        extensions: serde_json::Map::from_iter([(
            "name".to_string(),
            serde_json::Value::String("Live Product catalog".to_string()),
        )]),
        ..Default::default()
    }))
}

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
