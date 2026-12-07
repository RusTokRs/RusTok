use thiserror::Error;
use uuid::Uuid;

use rustok_index::{IndexQueryItem, IndexQueryPage, IndexValue};
use rustok_product::{
    ProductStorefrontTagHydration, StorefrontProductCardDetails, StorefrontProductList,
};

use super::storefront_shadow_executor::ProductStorefrontIndexShadowComparison;

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum ProductStorefrontIndexPublicProjectionError {
    #[error("Product Storefront Index item {entity_id} is missing projected root field {field}")]
    MissingField {
        entity_id: Uuid,
        field: &'static str,
    },
    #[error("Product Storefront Index item {entity_id} projects root field {field} more than once")]
    DuplicateField {
        entity_id: Uuid,
        field: &'static str,
    },
    #[error(
        "Product Storefront Index item {entity_id} projected root field {field} must be string or null"
    )]
    InvalidFieldValue {
        entity_id: Uuid,
        field: &'static str,
    },
    #[error(
        "Product Storefront Index item {entity_id} cannot establish Product translation parity for {field}"
    )]
    TranslationNotCovered {
        entity_id: Uuid,
        field: &'static str,
    },
}

/// Admit public fields only after the raw page is fixed. A null localized field means Index did not
/// project a value in the requested/fallback locales, not that Product has no translation at all.
/// Keep that page owner-native rather than manufacturing a title or handle.
pub(crate) fn project_product_storefront_index_page(
    page: IndexQueryPage,
) -> Result<IndexQueryPage, ProductStorefrontIndexPublicProjectionError> {
    for item in &page.items {
        require_localized_string(item, "title")?;
        require_localized_string(item, "handle")?;
    }
    Ok(page)
}

fn require_localized_string(
    item: &IndexQueryItem,
    field: &'static str,
) -> Result<(), ProductStorefrontIndexPublicProjectionError> {
    let value = unique_root_field(item, field)?;
    match value {
        IndexValue::String(_) => Ok(()),
        IndexValue::Null => Err(
            ProductStorefrontIndexPublicProjectionError::TranslationNotCovered {
                entity_id: item.entity_id,
                field,
            },
        ),
        _ => Err(
            ProductStorefrontIndexPublicProjectionError::InvalidFieldValue {
                entity_id: item.entity_id,
                field,
            },
        ),
    }
}

fn unique_root_field<'a>(
    item: &'a IndexQueryItem,
    field: &'static str,
) -> Result<&'a IndexValue, ProductStorefrontIndexPublicProjectionError> {
    let mut root_fields = item.fields.iter().filter(|projected| {
        projected.path.links().is_empty() && projected.path.field().as_str() == field
    });
    let value = &root_fields
        .next()
        .ok_or(ProductStorefrontIndexPublicProjectionError::MissingField {
            entity_id: item.entity_id,
            field,
        })?
        .value;
    if root_fields.next().is_some() {
        return Err(
            ProductStorefrontIndexPublicProjectionError::DuplicateField {
                entity_id: item.entity_id,
                field,
            },
        );
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProductStorefrontIndexCardDifference {
    PageShape,
    PublicProjectionUnavailable,
    ProjectedField {
        entity_id: Uuid,
        field: &'static str,
    },
    TagsUnavailable,
    Tags,
    DetailsUnavailable,
    Details,
}

/// Comparison evidence, not a serving decision or proof of a common snapshot.
pub(crate) fn compare_storefront_card_payload(
    authoritative: &StorefrontProductList,
    comparison: ProductStorefrontIndexShadowComparison,
    public: Option<&IndexQueryPage>,
    tag_hydration: Option<&ProductStorefrontTagHydration>,
    card_details: Option<&[StorefrontProductCardDetails]>,
) -> Result<(), ProductStorefrontIndexCardDifference> {
    use ProductStorefrontIndexCardDifference as Difference;

    if !comparison.is_match() {
        return Err(Difference::PageShape);
    }
    let public = public.ok_or(Difference::PublicProjectionUnavailable)?;
    if !public
        .items
        .iter()
        .map(|item| item.entity_id)
        .eq(authoritative.items.iter().map(|item| item.id))
    {
        return Err(Difference::PageShape);
    }
    for (owner, item) in authoritative.items.iter().zip(&public.items) {
        for (field, expected) in [
            ("id", IndexValue::Uuid(owner.id)),
            ("status", IndexValue::String(owner.status.to_string())),
            ("title", IndexValue::String(owner.title.clone())),
            ("handle", IndexValue::String(owner.handle.clone())),
            ("seller_id", optional_string(owner.seller_id.as_deref())),
            ("vendor", optional_string(owner.vendor.as_deref())),
            (
                "product_type",
                optional_string(owner.product_type.as_deref()),
            ),
            ("created_at", IndexValue::Timestamp(owner.created_at)),
            (
                "published_at",
                owner
                    .published_at
                    .map_or(IndexValue::Null, IndexValue::Timestamp),
            ),
        ] {
            if unique_root_field(item, field).ok() != Some(&expected) {
                return Err(Difference::ProjectedField {
                    entity_id: owner.id,
                    field,
                });
            }
        }
    }
    let tags = tag_hydration.ok_or(Difference::TagsUnavailable)?;
    if !tags
        .items
        .iter()
        .map(|item| (item.product_id, &item.tags))
        .eq(authoritative.items.iter().map(|item| (item.id, &item.tags)))
    {
        return Err(Difference::Tags);
    }
    let details = card_details.ok_or(Difference::DetailsUnavailable)?;
    if !details
        .iter()
        .map(|item| (item.product_id, &item.primary_image, &item.price_from))
        .eq(authoritative
            .items
            .iter()
            .map(|item| (item.id, &item.primary_image, &item.price_from)))
    {
        return Err(Difference::Details);
    }
    Ok(())
}

fn optional_string(value: Option<&str>) -> IndexValue {
    value.map_or(IndexValue::Null, |value| {
        IndexValue::String(value.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_index::{FieldName, FieldPath, IndexProjectedValue};

    fn projected(field: &str, value: IndexValue) -> IndexProjectedValue {
        IndexProjectedValue {
            path: FieldPath::new(FieldName::new(field).unwrap()),
            value,
        }
    }

    fn item(entity_id: Uuid, fields: Vec<IndexProjectedValue>) -> IndexQueryItem {
        IndexQueryItem {
            entity_id,
            relations: Vec::new(),
            fields,
            nested_relations: Vec::new(),
        }
    }

    fn value<'a>(item: &'a IndexQueryItem, field: &str) -> &'a IndexValue {
        &item
            .fields
            .iter()
            .find(|projected| {
                projected.path.links().is_empty() && projected.path.field().as_str() == field
            })
            .unwrap()
            .value
    }

    #[test]
    fn preserves_the_complete_page_after_validating_public_fields() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let tag_id = Uuid::new_v4();
        let page = IndexQueryPage {
            items: vec![
                item(
                    first,
                    vec![
                        projected("title", IndexValue::String("First".to_owned())),
                        projected("handle", IndexValue::String("first".to_owned())),
                        projected("vendor", IndexValue::Null),
                        projected("tag_ids", IndexValue::List(vec![IndexValue::Uuid(tag_id)])),
                    ],
                ),
                item(
                    second,
                    vec![
                        projected("title", IndexValue::String("Existing".to_owned())),
                        projected("handle", IndexValue::String("existing".to_owned())),
                        projected("vendor", IndexValue::String("Vendor".to_owned())),
                        projected("tag_ids", IndexValue::List(Vec::new())),
                    ],
                ),
            ],
            exact_count: Some(9),
            has_more: true,
            next_cursor: Some("opaque-cursor".to_owned()),
        };

        let projected = project_product_storefront_index_page(page).unwrap();
        assert_eq!(
            projected
                .items
                .iter()
                .map(|item| item.entity_id)
                .collect::<Vec<_>>(),
            vec![first, second]
        );
        assert_eq!(projected.exact_count, Some(9));
        assert!(projected.has_more);
        assert_eq!(projected.next_cursor.as_deref(), Some("opaque-cursor"));
        assert_eq!(
            value(&projected.items[0], "title"),
            &IndexValue::String("First".to_owned())
        );
        assert_eq!(
            value(&projected.items[0], "handle"),
            &IndexValue::String("first".to_owned())
        );
        assert_eq!(value(&projected.items[0], "vendor"), &IndexValue::Null);
        assert_eq!(
            value(&projected.items[0], "tag_ids"),
            &IndexValue::List(vec![IndexValue::Uuid(tag_id)])
        );
        assert_eq!(
            value(&projected.items[1], "title"),
            &IndexValue::String("Existing".to_owned())
        );
        assert_eq!(
            value(&projected.items[1], "handle"),
            &IndexValue::String("existing".to_owned())
        );
    }

    #[test]
    fn fails_closed_on_uncovered_title_or_handle() {
        for missing in ["title", "handle"] {
            let entity_id = Uuid::new_v4();
            let page = IndexQueryPage {
                items: vec![item(
                    entity_id,
                    ["title", "handle"]
                        .into_iter()
                        .map(|field| {
                            projected(
                                field,
                                if field == missing {
                                    IndexValue::Null
                                } else {
                                    IndexValue::String("known".to_owned())
                                },
                            )
                        })
                        .collect(),
                )],
                exact_count: Some(1),
                has_more: false,
                next_cursor: None,
            };
            assert_eq!(
                project_product_storefront_index_page(page).unwrap_err(),
                ProductStorefrontIndexPublicProjectionError::TranslationNotCovered {
                    entity_id,
                    field: missing,
                }
            );
        }
    }

    #[test]
    fn fails_closed_on_missing_duplicate_or_wrong_typed_public_fields() {
        let missing = IndexQueryPage {
            items: vec![item(
                Uuid::new_v4(),
                vec![projected("title", IndexValue::String("Title".to_owned()))],
            )],
            exact_count: Some(1),
            has_more: false,
            next_cursor: None,
        };
        assert!(matches!(
            project_product_storefront_index_page(missing),
            Err(ProductStorefrontIndexPublicProjectionError::MissingField {
                field: "handle",
                ..
            })
        ));

        let duplicate = IndexQueryPage {
            items: vec![item(
                Uuid::new_v4(),
                vec![
                    projected("title", IndexValue::Null),
                    projected("title", IndexValue::String("duplicate".to_owned())),
                    projected("handle", IndexValue::Null),
                ],
            )],
            exact_count: Some(1),
            has_more: false,
            next_cursor: None,
        };
        assert!(matches!(
            project_product_storefront_index_page(duplicate),
            Err(ProductStorefrontIndexPublicProjectionError::DuplicateField { field: "title", .. })
        ));

        let wrong_typed = IndexQueryPage {
            items: vec![item(
                Uuid::new_v4(),
                vec![
                    projected("title", IndexValue::Uuid(Uuid::new_v4())),
                    projected("handle", IndexValue::Null),
                ],
            )],
            exact_count: Some(1),
            has_more: false,
            next_cursor: None,
        };
        assert!(matches!(
            project_product_storefront_index_page(wrong_typed),
            Err(
                ProductStorefrontIndexPublicProjectionError::InvalidFieldValue {
                    field: "title",
                    ..
                }
            )
        ));
    }
}
