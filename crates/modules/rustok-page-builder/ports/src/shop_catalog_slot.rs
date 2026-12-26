//! Declarative Product catalog mounts in a published Shop assignment.
//!
//! Fly preserves these inert markers as part of the reviewed, immutable
//! artifact. Only the storefront's admitted Shop renderer can provide the
//! Product view. Markers cannot choose credentials, URLs, catalog scope or
//! any executable behavior.

pub const SHOP_CATALOG_SLOT_ATTRIBUTE: &str = "data-rustok-shop-catalog";
pub const SHOP_CATALOG_CATEGORY_ATTRIBUTE: &str = "data-rustok-shop-category";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Invalid Shop catalog category marker")]
pub struct InvalidShopCatalogCategory;

/// Only dedicated arrivals consume this optional structural category ID.
/// A malformed value is not the same as an unfiltered selection.
pub fn parse_shop_catalog_category(
    value: Option<&str>,
) -> Result<Option<uuid::Uuid>, InvalidShopCatalogCategory> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    uuid::Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.hyphenated().to_string() == value)
        .map(Some)
        .ok_or(InvalidShopCatalogCategory)
}
/// Original combined slot; kept readable in already-published artifacts.
pub const SHOP_CATALOG_SLOT_VERSION: &str = "v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShopCatalogSlot {
    Overview,
    Categories,
    NewProducts,
    NewProductsCompact,
    NewProductsExtended,
}

impl ShopCatalogSlot {
    pub const PALETTE: [Self; 3] = [Self::Overview, Self::Categories, Self::NewProducts];
    pub const ARRIVALS: [Self; 3] = [
        Self::NewProductsCompact,
        Self::NewProducts,
        Self::NewProductsExtended,
    ];
    pub const ALL: [Self; 5] = [
        Self::Overview,
        Self::Categories,
        Self::NewProductsCompact,
        Self::NewProducts,
        Self::NewProductsExtended,
    ];

    pub const fn product_count(self) -> Option<u64> {
        match self {
            Self::NewProductsCompact => Some(4),
            Self::NewProducts => Some(8),
            Self::NewProductsExtended => Some(12),
            Self::Overview | Self::Categories => None,
        }
    }

    /// Closed, versioned options. Unknown values do not mount any content.
    pub fn from_marker(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.marker() == value)
    }

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Overview => SHOP_CATALOG_SLOT_VERSION,
            Self::Categories => "categories-v1",
            Self::NewProducts => "new-products-v1",
            Self::NewProductsCompact => "new-products-4-v1",
            Self::NewProductsExtended => "new-products-12-v1",
        }
    }

    /// Cheap SSR guard, not HTML parsing or admission. The browser renderer
    /// still matches an actual empty div within its own published artifact.
    pub fn may_occur_in(self, html: &str) -> bool {
        html.contains(&format!(
            r#"{SHOP_CATALOG_SLOT_ATTRIBUTE}="{}""#,
            self.marker()
        ))
    }

    /// Single authored node used by the Pages editor palette and the starter.
    pub fn component(self, id: Option<String>) -> fly::ComponentNode {
        let name = match self {
            Self::Overview => "Live Product catalog",
            Self::Categories => "Shop categories",
            Self::NewProducts | Self::NewProductsCompact | Self::NewProductsExtended => {
                "Shop new arrivals"
            }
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
    fn arrival_options_keep_the_legacy_eight_and_reject_unrecognized_counts() {
        assert_eq!(
            ShopCatalogSlot::ARRIVALS.map(ShopCatalogSlot::product_count),
            [Some(4), Some(8), Some(12)]
        );
        assert_eq!(
            ShopCatalogSlot::from_marker("new-products-v1"),
            Some(ShopCatalogSlot::NewProducts)
        );
        assert_eq!(ShopCatalogSlot::from_marker("new-products-50-v1"), None);
        assert_eq!(ShopCatalogSlot::Overview.product_count(), None);
    }

    #[test]
    fn category_marker_only_accepts_an_exact_non_nil_uuid_or_no_filter() {
        let category = "deadbeef-0000-4000-8000-000000000001";
        assert_eq!(parse_shop_catalog_category(None), Ok(None));
        assert_eq!(parse_shop_catalog_category(Some("")), Ok(None));
        assert_eq!(
            parse_shop_catalog_category(Some(category)),
            Ok(uuid::Uuid::parse_str(category).ok())
        );
        for invalid in [
            " ",
            "DEADBEEF-0000-4000-8000-000000000001",
            "00000000-0000-0000-0000-000000000000",
            "/catalog",
        ] {
            assert_eq!(
                parse_shop_catalog_category(Some(invalid)),
                Err(InvalidShopCatalogCategory)
            );
        }
    }

    #[test]
    fn slot_prefilters_are_versioned_and_distinct() {
        for slot in ShopCatalogSlot::ALL {
            let html = format!(
                r#"<div id="catalog" {SHOP_CATALOG_SLOT_ATTRIBUTE}="{}"></div>"#,
                slot.marker()
            );
            assert!(slot.may_occur_in(&html), "{html}");
            assert!(
                ShopCatalogSlot::ALL
                    .into_iter()
                    .all(|candidate| candidate == slot || !candidate.may_occur_in(&html))
            );
        }
        assert!(
            !ShopCatalogSlot::ALL
                .into_iter()
                .any(|slot| slot.may_occur_in(r#"<div data-rustok-shop-catalog="v2"></div>"#))
        );
    }
}
