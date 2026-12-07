use thiserror::Error;
use uuid::Uuid;

use rustok_index::{IndexQueryItem, IndexQueryPage, IndexValue};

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
