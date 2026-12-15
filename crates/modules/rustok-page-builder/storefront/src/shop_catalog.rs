//! Parse the browser-facing, published Shop fragment before starting owner reads.
use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use rustok_page_builder::shop_catalog_slot::{
    SHOP_CATALOG_CATEGORY_ATTRIBUTE, SHOP_CATALOG_SLOT_ATTRIBUTE, parse_shop_catalog_category,
};

use crate::{ShopCatalogRequest, ShopCatalogSlot};

/// Match the bridge's first eligible actual elements in DOM order. Return at
/// most one category directory source and one product source, and never use
/// a class, script literal, comment, template or nonempty container as a slot.
pub fn discover_shop_catalog_sources(html: &str) -> Vec<ShopCatalogRequest> {
    // Most Fly artifacts use the lowercase spelling; accept HTML's
    // ASCII-insensitive attribute spelling for older/imported fragments too.
    let marker = SHOP_CATALOG_SLOT_ATTRIBUTE.as_bytes();
    if !html.contains(SHOP_CATALOG_SLOT_ATTRIBUTE)
        && !html
            .as_bytes()
            .windows(marker.len())
            .any(|part| part.eq_ignore_ascii_case(marker))
    {
        return Vec::new();
    }
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        true,
    )
    .one(html);
    let mut categories = false;
    let mut overview = false;
    let mut arrivals = None;
    let mut pending = vec![dom.document];
    while let Some(node) = pending.pop() {
        if let NodeData::Element { name, attrs, .. } = &node.data {
            let attrs = attrs.borrow();
            let attr = |key: &str| {
                attrs
                    .iter()
                    .find(|a| {
                        let local: &str = a.name.local.as_ref();
                        a.name.ns == ns!() && local == key
                    })
                    .map(|a| a.value.as_ref())
            };
            if attr("data-fly-page-body").is_some()
                || attr("data-rustok-page-builder-storefront").is_some()
            {
                continue;
            }
            if name.ns == ns!(html) && name.local == local_name!("div") {
                if let Some(kind) =
                    attr(SHOP_CATALOG_SLOT_ATTRIBUTE).and_then(ShopCatalogSlot::from_marker)
                {
                    if empty_slot(&node) {
                        match kind {
                            ShopCatalogSlot::Overview => overview = true,
                            ShopCatalogSlot::Categories => categories = true,
                            _ if arrivals.is_none() => {
                                if let Ok(category_id) = parse_shop_catalog_category(attr(
                                    SHOP_CATALOG_CATEGORY_ATTRIBUTE,
                                )) {
                                    arrivals = Some(ShopCatalogRequest {
                                        kind,
                                        category_id: category_id.map(|id| id.to_string()),
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if categories && arrivals.is_some() {
            break;
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    if !categories && arrivals.is_none() && overview {
        categories = true;
        arrivals = Some(ShopCatalogRequest {
            kind: ShopCatalogSlot::NewProducts,
            category_id: None,
        });
    }
    let mut sources = Vec::with_capacity(2);
    if categories {
        sources.push(ShopCatalogRequest {
            kind: ShopCatalogSlot::Categories,
            category_id: None,
        });
    }
    sources.extend(arrivals);
    sources
}

fn empty_slot(node: &Handle) -> bool {
    node.children
        .borrow()
        .iter()
        .all(|child| match &child.data {
            NodeData::Element { .. } => false,
            NodeData::Text { contents } => contents.borrow().chars().all(|character| {
                // Exactly ECMAScript String.trim whitespace, including BOM and
                // excluding NEL, so malformed and empty nodes agree in the bridge.
                matches!(character, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}'
                | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}'
                | '\u{205f}' | '\u{3000}' | '\u{feff}')
            }),
            _ => true,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_false_candidates_and_picks_the_first_eligible_filtered_arrivals() {
        let html = r#"
          <!-- <div data-rustok-shop-catalog="new-products-12-v1"></div> -->
          <template><div data-rustok-shop-catalog="new-products-v1"></div></template>
          <div data-rustok-shop-catalog="new-products-12-v1" data-rustok-shop-category="BAD"></div>
          <div data-rustok-shop-catalog="new-products-12-v1" data-rustok-shop-category="00000000-0000-0000-0000-000000000000"></div>
          <div data-rustok-shop-catalog="new-products-v1"><span></span></div>
          <div data-rustok-shop-catalog="new-products-4-v1" data-rustok-shop-category="aaaaaaaa-1111-4444-abcd-111111111111"></div>
          <div data-rustok-shop-catalog="new-products-12-v1"></div>
          <div data-rustok-shop-catalog="v1"></div>
        "#;
        assert_eq!(
            discover_shop_catalog_sources(html),
            [ShopCatalogRequest {
                kind: ShopCatalogSlot::NewProductsCompact,
                category_id: Some("aaaaaaaa-1111-4444-abcd-111111111111".into()),
            }]
        );
    }

    #[test]
    fn keeps_legacy_combined_as_unfiltered_when_no_dedicated_slot_is_eligible() {
        let html = r#"
          <div data-fly-page-body><div data-rustok-shop-catalog="categories-v1"></div></div>
          <div data-rustok-shop-catalog="new-products-v1" data-rustok-shop-category=" "></div>
          <div data-rustok-shop-catalog="v1" data-rustok-shop-category="garbage"></div>
        "#;
        assert_eq!(
            discover_shop_catalog_sources(html),
            [
                ShopCatalogRequest {
                    kind: ShopCatalogSlot::Categories,
                    category_id: None
                },
                ShopCatalogRequest {
                    kind: ShopCatalogSlot::NewProducts,
                    category_id: None
                },
            ]
        );
    }
}
