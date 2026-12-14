//! Declarative Product catalog mounts in a published Shop assignment.
//!
//! Fly preserves these inert markers as part of the reviewed, immutable
//! artifact. Only the storefront's admitted Shop renderer can provide the
//! Product view. Markers cannot choose credentials, URLs, catalog settings or
//! any executable behavior.

pub const SHOP_CATALOG_SLOT_ATTRIBUTE: &str = "data-rustok-shop-catalog";
/// Original combined slot; kept readable in already-published artifacts.
pub const SHOP_CATALOG_SLOT_VERSION: &str = "v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShopCatalogSlot {
    Overview,
    Categories,
    NewProducts,
}

impl ShopCatalogSlot {
    pub const ALL: [Self; 3] = [Self::Overview, Self::Categories, Self::NewProducts];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Overview => SHOP_CATALOG_SLOT_VERSION,
            Self::Categories => "categories-v1",
            Self::NewProducts => "new-products-v1",
        }
    }

    /// Cheap SSR guard, not HTML parsing or admission. The browser renderer
    /// still matches an actual empty div within its own published artifact.
    pub fn may_occur_in(self, html: &str) -> bool {
        let attr = match self {
            Self::Overview => "data-rustok-shop-catalog=\"v1\"",
            Self::Categories => "data-rustok-shop-catalog=\"categories-v1\"",
            Self::NewProducts => "data-rustok-shop-catalog=\"new-products-v1\"",
        };
        html.contains(attr)
    }

    /// Single authored node used by the Pages editor palette and the starter.
    pub fn component(self, id: Option<String>) -> fly::ComponentNode {
        let name = match self {
            Self::Overview => "Live Product catalog",
            Self::Categories => "Shop categories",
            Self::NewProducts => "Shop new arrivals",
        };
        fly::ComponentNode::Object(Box::new(fly::ComponentObject {
            id,
            component_type: Some("container".to_string()),
            tag_name: Some("div".to_string()),
            attributes: serde_json::Map::from_iter([(
                SHOP_CATALOG_SLOT_ATTRIBUTE.to_string(),
                serde_json::Value::String(self.marker().to_string()),
            )]),
            extensions: serde_json::Map::from_iter([(
                "name".to_string(),
                serde_json::Value::String(name.to_string()),
            )]),
            ..Default::default()
        }))
    }
}

/// The existing Product Showcase starter keeps its combined slot.
pub fn shop_catalog_slot_component(id: Option<String>) -> fly::ComponentNode {
    ShopCatalogSlot::Overview.component(id)
}

/// Compatibility guard for existing combined markers.
pub fn may_contain_shop_catalog_slot(html: &str) -> bool {
    ShopCatalogSlot::Overview.may_occur_in(html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_prefilters_are_versioned_and_distinct() {
        for slot in ShopCatalogSlot::ALL {
            let html = format!(r#"<div id="catalog" {SHOP_CATALOG_SLOT_ATTRIBUTE}="{}"></div>"#, slot.marker());
            assert!(slot.may_occur_in(&html), "{html}");
            assert!(ShopCatalogSlot::ALL.into_iter()
                .all(|candidate| candidate == slot || !candidate.may_occur_in(&html)));
        }
        assert!(!ShopCatalogSlot::ALL.into_iter()
            .any(|slot| slot.may_occur_in(r#"<div data-rustok-shop-catalog="v2"></div>"#)));
    }
}
