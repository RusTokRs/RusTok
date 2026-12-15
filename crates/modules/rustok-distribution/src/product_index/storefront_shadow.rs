use thiserror::Error;
use uuid::Uuid;

use rustok_index::{
    EntityName, FieldName, FieldPath, FilterExpr, IndexQuery, IndexQueryScope, IndexValue,
    LocaleKey, LocalizedEntityQuery, LocalizedProjectionFallback, ModuleName, OrderDirection,
    OrderExpr, Pagination, SchemaRef, SchemaVersion,
};
use rustok_product::{
    ProductAttributeTermExpr, ProductResolvedAttributeFilter, StorefrontProductListQuery,
    StorefrontProductSortBy, StorefrontProductSortDirection, entities::product::ProductStatus,
    group_product_attribute_filters,
};

use super::PRODUCT_SCHEMA_ROUTING_KEY;

const MAX_INDEX_OFFSET_DEPTH: u64 = 10_000;
const MAX_STOREFRONT_ATTRIBUTE_FILTERS: usize = 8;

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum ProductStorefrontIndexShadowError {
    #[error("Product Storefront Index shadow query requires a non-nil tenant")]
    NilTenant,
    #[error("Product Storefront Index shadow query requires a current public channel id")]
    PublicChannelRequired,
    #[error("Product Storefront Index shadow query received a nil public channel id")]
    NilPublicChannel,
    #[error("Product Storefront Index shadow query locale contract is invalid")]
    InvalidLocale,
    #[error("Product Storefront Index shadow query schema contract is invalid")]
    InvalidSchemaContract,
    #[error("Product Storefront Index shadow query pagination is invalid")]
    InvalidPagination,
    #[error("Product Storefront Index shadow query offset exceeds the Index bounded offset depth")]
    OffsetTooDeep,
    #[error(
        "Product Storefront title search stays on the owner until literal-search parity is proven"
    )]
    TitleSearchOwnerNative,
    #[error("Product storefront tag membership must be resolved by the Product owner")]
    TagFilterOwnerNative,
    #[error("price filter must be evaluated by the selected Product and Pricing owners")]
    PriceFilterOwnerNative,
    #[error(
        "resolved Product attribute filters do not match the owner Storefront filter identities"
    )]
    AttributeFilterResolutionMismatch,
    #[error("resolved Product attribute term expression is invalid")]
    InvalidAttributeTermPredicate,
    #[error("resolved Product subtree does not match the requested category")]
    CategoryResolutionMismatch,
}

/// Build the Product Storefront query used only for shadow/equivalence work.
///
/// `resolved_attribute_filters` must come from the Product-owned Storefront filter resolution
/// capability. Distribution translates the neutral Product expression shape into Index predicates but
/// never resolves Product attribute codes, option codes or storage identities itself.
///
/// A public channel ID is mandatory in this source slice. The owner channel-less contract means
/// "metadata unrestricted only", while the current `sales_channel_ids` projection cannot distinguish
/// unrestricted from a restricted Product that currently contains every channel. Authoritative
/// channel-less execution therefore remains fail-closed.
pub(crate) fn build_product_storefront_index_shadow_query(
    tenant_id: Uuid,
    requested_locale: &str,
    fallback_locale: &str,
    public_channel_id: Option<Uuid>,
    owner: &StorefrontProductListQuery,
    category_subtree: Option<Vec<Uuid>>,
    resolved_attribute_filters: Vec<ProductResolvedAttributeFilter>,
) -> Result<LocalizedEntityQuery, ProductStorefrontIndexShadowError> {
    if tenant_id.is_nil() {
        return Err(ProductStorefrontIndexShadowError::NilTenant);
    }
    let public_channel_id =
        public_channel_id.ok_or(ProductStorefrontIndexShadowError::PublicChannelRequired)?;
    if public_channel_id.is_nil() {
        return Err(ProductStorefrontIndexShadowError::NilPublicChannel);
    }

    let requested_locale = LocaleKey::new(requested_locale)
        .map_err(|_| ProductStorefrontIndexShadowError::InvalidLocale)?;
    let fallback_locale = LocaleKey::new(fallback_locale)
        .map_err(|_| ProductStorefrontIndexShadowError::InvalidLocale)?;

    if owner.page == 0 || owner.per_page == 0 || owner.per_page > 48 {
        return Err(ProductStorefrontIndexShadowError::InvalidPagination);
    }
    let offset = owner
        .page
        .checked_sub(1)
        .and_then(|page| page.checked_mul(owner.per_page))
        .ok_or(ProductStorefrontIndexShadowError::InvalidPagination)?;
    if offset > MAX_INDEX_OFFSET_DEPTH {
        return Err(ProductStorefrontIndexShadowError::OffsetTooDeep);
    }
    let limit = u32::try_from(owner.per_page)
        .map_err(|_| ProductStorefrontIndexShadowError::InvalidPagination)?;

    reject_owner_title_search(owner.search.as_deref())?;
    reject_owner_tag_filter(owner.tag_id)?;
    reject_owner_price_filter(owner.price_filter.as_ref())?;
    let attribute_filters = resolved_attribute_filters_to_index(owner, resolved_attribute_filters)?;

    let mut filters = vec![
        FilterExpr::Eq(
            root_field("status")?,
            IndexValue::String(ProductStatus::Active.to_string()),
        ),
        FilterExpr::IsNull(root_field("published_at")?, false),
        FilterExpr::Contains(
            root_field("sales_channel_ids")?,
            IndexValue::Uuid(public_channel_id),
        ),
    ];
    if let Some(category_filter) = category_filter(owner.category_id, category_subtree)? {
        filters.push(category_filter);
    }
    filters.extend(attribute_filters);

    let direction = match owner.sort_direction {
        StorefrontProductSortDirection::Asc => OrderDirection::Asc,
        StorefrontProductSortDirection::Desc => OrderDirection::Desc,
    };
    let timestamp_fields = match owner.sort_by {
        StorefrontProductSortBy::PublishedAt => ["published_at", "created_at"],
        StorefrontProductSortBy::CreatedAt => ["created_at", "published_at"],
    };
    let order_by = timestamp_fields
        .into_iter()
        .map(|field| {
            Ok(OrderExpr {
                field: root_field(field)?,
                direction,
            })
        })
        .collect::<Result<Vec<_>, ProductStorefrontIndexShadowError>>()?;

    let query = IndexQuery {
        scope: IndexQueryScope {
            tenant_id,
            locale: Some(requested_locale),
        },
        schema: product_schema_ref()?,
        fields: [
            "id",
            "status",
            "title",
            "handle",
            "seller_id",
            "vendor",
            "product_type",
            "tag_ids",
            "created_at",
            "published_at",
        ]
        .into_iter()
        .map(root_field)
        .collect::<Result<Vec<_>, _>>()?,
        filter: Some(FilterExpr::And(filters)),
        order_by,
        pagination: Pagination::Offset { limit, offset },
        include_exact_count: true,
    };

    Ok(
        LocalizedEntityQuery::new(query, Some(fallback_locale), None)
            .with_localized_projection_fields([root_field("title")?, root_field("handle")?])
            .with_localized_projection_fallback(LocalizedProjectionFallback::Null)
            .with_identity_order_direction(direction),
    )
}

pub(crate) fn reject_owner_tag_filter(
    tag_id: Option<Uuid>,
) -> Result<(), ProductStorefrontIndexShadowError> {
    if tag_id.is_some() {
        return Err(ProductStorefrontIndexShadowError::TagFilterOwnerNative);
    }
    Ok(())
}

pub(crate) fn reject_owner_price_filter(
    price_filter: Option<&rustok_product::StorefrontPriceFilter>,
) -> Result<(), ProductStorefrontIndexShadowError> {
    if price_filter.is_some() {
        return Err(ProductStorefrontIndexShadowError::PriceFilterOwnerNative);
    }
    Ok(())
}

pub(crate) fn reject_owner_title_search(
    search: Option<&str>,
) -> Result<(), ProductStorefrontIndexShadowError> {
    if search.is_some_and(|search| !search.trim().is_empty()) {
        return Err(ProductStorefrontIndexShadowError::TitleSearchOwnerNative);
    }
    Ok(())
}

fn resolved_attribute_filters_to_index(
    owner: &StorefrontProductListQuery,
    resolved: Vec<ProductResolvedAttributeFilter>,
) -> Result<Vec<FilterExpr>, ProductStorefrontIndexShadowError> {
    // The owner groups one selection per attribute code (`group_product_attribute_filters`), so a
    // repeated code such as `color=red;color=blue` is one OR predicate per attribute instead of two
    // AND-ed predicates. The resolution must answer with exactly those codes, in the same order.
    let selections = group_product_attribute_filters(owner.attribute_filters.as_slice());
    if selections.len() > MAX_STOREFRONT_ATTRIBUTE_FILTERS || resolved.len() != selections.len() {
        return Err(ProductStorefrontIndexShadowError::AttributeFilterResolutionMismatch);
    }
    let codes_match = selections
        .iter()
        .zip(&resolved)
        .all(|(selection, resolved)| selection.code.eq_ignore_ascii_case(resolved.code.as_str()));
    if !codes_match {
        return Err(ProductStorefrontIndexShadowError::AttributeFilterResolutionMismatch);
    }

    resolved
        .into_iter()
        .map(|resolved| product_term_expr_to_index(resolved.predicate))
        .collect()
}

fn product_term_expr_to_index(
    expression: ProductAttributeTermExpr,
) -> Result<FilterExpr, ProductStorefrontIndexShadowError> {
    match expression {
        ProductAttributeTermExpr::Term(term) => {
            if term.is_empty() {
                return Err(ProductStorefrontIndexShadowError::InvalidAttributeTermPredicate);
            }
            Ok(FilterExpr::Contains(
                root_field("attribute_terms")?,
                IndexValue::String(term),
            ))
        }
        ProductAttributeTermExpr::And(children) => {
            if children.is_empty() {
                return Err(ProductStorefrontIndexShadowError::InvalidAttributeTermPredicate);
            }
            Ok(FilterExpr::And(
                children
                    .into_iter()
                    .map(product_term_expr_to_index)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        ProductAttributeTermExpr::Or(children) => {
            if children.is_empty() {
                return Err(ProductStorefrontIndexShadowError::InvalidAttributeTermPredicate);
            }
            Ok(FilterExpr::Or(
                children
                    .into_iter()
                    .map(product_term_expr_to_index)
                    .collect::<Result<Vec<_>, _>>()?,
            ))
        }
        ProductAttributeTermExpr::Not(child) => Ok(FilterExpr::Not(Box::new(
            product_term_expr_to_index(*child)?,
        ))),
        ProductAttributeTermExpr::Never => never_matches(),
    }
}

fn never_matches() -> Result<FilterExpr, ProductStorefrontIndexShadowError> {
    // Index only accepts null checks on nullable fields. Both checks together
    // are false for every row without binding an artificial identity.
    let field = root_field("published_at")?;
    Ok(FilterExpr::And(vec![
        FilterExpr::IsNull(field.clone(), true),
        FilterExpr::IsNull(field, false),
    ]))
}

fn category_filter(
    requested: Option<Uuid>,
    resolved: Option<Vec<Uuid>>,
) -> Result<Option<FilterExpr>, ProductStorefrontIndexShadowError> {
    match (requested, resolved) {
        (None, None) => Ok(None),
        (Some(_), Some(ids)) if ids.is_empty() => Ok(Some(never_matches()?)),
        (Some(root), Some(ids)) if ids.contains(&root) => Ok(Some(FilterExpr::In(
            root_field("primary_category_id")?,
            ids.into_iter().map(IndexValue::Uuid).collect(),
        ))),
        _ => Err(ProductStorefrontIndexShadowError::CategoryResolutionMismatch),
    }
}

fn product_schema_ref() -> Result<SchemaRef, ProductStorefrontIndexShadowError> {
    Ok(SchemaRef {
        module: ModuleName::new("rustok-product")
            .map_err(|_| ProductStorefrontIndexShadowError::InvalidSchemaContract)?,
        entity: EntityName::new("product")
            .map_err(|_| ProductStorefrontIndexShadowError::InvalidSchemaContract)?,
        version: SchemaVersion::new(PRODUCT_SCHEMA_ROUTING_KEY),
    })
}

fn root_field(name: &str) -> Result<FieldPath, ProductStorefrontIndexShadowError> {
    Ok(FieldPath::new(FieldName::new(name).map_err(|_| {
        ProductStorefrontIndexShadowError::InvalidSchemaContract
    })?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_product::{ProductResolvedAttributeFilter, StorefrontProductListQueryExt};

    fn owner_query(direction: StorefrontProductSortDirection) -> StorefrontProductListQuery {
        StorefrontProductListQuery::try_from_transport_with_attribute_filters(
            None,
            Some(Uuid::new_v4().to_string()),
            Some("published_at".to_owned()),
            Some(match direction {
                StorefrontProductSortDirection::Asc => "asc".to_owned(),
                StorefrontProductSortDirection::Desc => "desc".to_owned(),
            }),
            vec!["brand=acme".to_owned()],
        )
        .unwrap()
        .with_pagination(2, 12)
    }

    fn attribute_term() -> ProductResolvedAttributeFilter {
        ProductResolvedAttributeFilter {
            code: "brand".to_owned(),
            predicate: ProductAttributeTermExpr::Term(
                "00000000-0000-0000-0000-000000000001|text||61636d65".to_owned(),
            ),
        }
    }

    #[test]
    fn category_filter_preserves_the_owner_subtree_and_rejects_unresolved_filters() {
        let root = Uuid::from_u128(1);
        let child = Uuid::from_u128(2);
        let sibling = Uuid::from_u128(3);
        let filter = category_filter(Some(root), Some(vec![root, child])).unwrap();
        assert_eq!(
            filter,
            Some(FilterExpr::In(
                root_field("primary_category_id").unwrap(),
                vec![IndexValue::Uuid(root), IndexValue::Uuid(child)],
            )),
        );
        assert_eq!(
            category_filter(Some(root), Some(Vec::new())).unwrap(),
            Some(never_matches().unwrap()),
        );
        assert_eq!(category_filter(None, None).unwrap(), None);
        for missing in [None, Some(vec![sibling])] {
            assert_eq!(
                category_filter(Some(root), missing),
                Err(ProductStorefrontIndexShadowError::CategoryResolutionMismatch),
            );
        }
    }

    #[test]
    fn category_expansion_over_the_total_query_budget_is_not_truncated() {
        let owner = owner_query(StorefrontProductSortDirection::Asc);
        let root = owner.category_id.unwrap();
        let mut subtree = vec![root];
        subtree.extend((1..=1023).map(Uuid::from_u128));
        let query = build_product_storefront_index_shadow_query(
            Uuid::new_v4(),
            "fi",
            "en",
            Some(Uuid::new_v4()),
            &owner,
            Some(subtree),
            vec![attribute_term()],
        )
        .unwrap();
        assert!(matches!(
            query.validate_shape(),
            Err(rustok_index::DomainError::TooManyFilterOperands),
        ));
    }

    #[test]
    fn maps_product_owned_terms_projection_order_and_page_to_localized_fold() {
        let tenant = Uuid::new_v4();
        let channel = Uuid::new_v4();
        let owner = owner_query(StorefrontProductSortDirection::Desc);
        let query = build_product_storefront_index_shadow_query(
            tenant,
            "fi",
            "en",
            Some(channel),
            &owner,
            owner.category_id.map(|category_id| vec![category_id]),
            vec![attribute_term()],
        )
        .unwrap();

        assert_eq!(query.query.scope.tenant_id, tenant);
        assert_eq!(query.identity_order_direction, OrderDirection::Desc);
        assert_eq!(query.query.order_by.len(), 2);
        assert!(
            query
                .query
                .order_by
                .iter()
                .all(|order| order.direction == OrderDirection::Desc)
        );
        assert_eq!(
            query.query.order_by[0].field.field().as_str(),
            "published_at"
        );
        assert_eq!(query.query.order_by[1].field.field().as_str(), "created_at");
        assert!(matches!(
            query.query.pagination,
            Pagination::Offset {
                limit: 12,
                offset: 12
            }
        ));
        assert_eq!(query.any_locale_filter, None);
        assert_eq!(query.localized_projection_fields.len(), 2);
    }

    #[test]
    fn product_never_expression_becomes_false_root_predicate() {
        let owner = owner_query(StorefrontProductSortDirection::Asc);
        let resolved = ProductResolvedAttributeFilter {
            code: "brand".to_owned(),
            predicate: ProductAttributeTermExpr::Never,
        };
        let query = build_product_storefront_index_shadow_query(
            Uuid::new_v4(),
            "fi",
            "en",
            Some(Uuid::new_v4()),
            &owner,
            owner.category_id.map(|category_id| vec![category_id]),
            vec![resolved],
        )
        .unwrap();
        let Some(FilterExpr::And(filters)) = query.query.filter else {
            panic!("shadow query root filter must be AND");
        };
        assert!(filters.contains(&never_matches().unwrap()));
    }

    #[test]
    fn fails_closed_without_public_channel_or_matching_owner_resolution() {
        let owner = owner_query(StorefrontProductSortDirection::Asc);
        assert_eq!(
            build_product_storefront_index_shadow_query(
                Uuid::new_v4(),
                "fi",
                "en",
                None,
                &owner,
                owner.category_id.map(|category_id| vec![category_id]),
                vec![attribute_term()],
            ),
            Err(ProductStorefrontIndexShadowError::PublicChannelRequired)
        );
        assert_eq!(
            build_product_storefront_index_shadow_query(
                Uuid::new_v4(),
                "fi",
                "en",
                Some(Uuid::new_v4()),
                &owner,
                owner.category_id.map(|category_id| vec![category_id]),
                Vec::new(),
            ),
            Err(ProductStorefrontIndexShadowError::AttributeFilterResolutionMismatch)
        );
        let wrong = ProductResolvedAttributeFilter {
            code: "other".to_owned(),
            predicate: ProductAttributeTermExpr::Term("term".to_owned()),
        };
        assert_eq!(
            build_product_storefront_index_shadow_query(
                Uuid::new_v4(),
                "fi",
                "en",
                Some(Uuid::new_v4()),
                &owner,
                owner.category_id.map(|category_id| vec![category_id]),
                vec![wrong],
            ),
            Err(ProductStorefrontIndexShadowError::AttributeFilterResolutionMismatch)
        );
    }

    #[test]
    fn rejects_empty_product_term_expression() {
        let owner = owner_query(StorefrontProductSortDirection::Asc);
        let invalid = ProductResolvedAttributeFilter {
            code: "brand".to_owned(),
            predicate: ProductAttributeTermExpr::Or(Vec::new()),
        };
        assert_eq!(
            build_product_storefront_index_shadow_query(
                Uuid::new_v4(),
                "fi",
                "en",
                Some(Uuid::new_v4()),
                &owner,
                owner.category_id.map(|category_id| vec![category_id]),
                vec![invalid],
            ),
            Err(ProductStorefrontIndexShadowError::InvalidAttributeTermPredicate)
        );
    }

    #[test]
    fn fails_closed_when_owner_page_exceeds_bounded_index_offset() {
        let mut owner = owner_query(StorefrontProductSortDirection::Asc);
        owner.page = 1_000;
        assert_eq!(
            build_product_storefront_index_shadow_query(
                Uuid::new_v4(),
                "fi",
                "en",
                Some(Uuid::new_v4()),
                &owner,
                owner.category_id.map(|category_id| vec![category_id]),
                vec![attribute_term()],
            ),
            Err(ProductStorefrontIndexShadowError::OffsetTooDeep)
        );
    }

    #[test]
    fn keeps_nonempty_title_search_on_the_owner() {
        let mut owner = owner_query(StorefrontProductSortDirection::Asc);
        for search in [" needle ", "%", "_", "!", r"\_", "café"] {
            assert_eq!(
                reject_owner_title_search(Some(search)),
                Err(ProductStorefrontIndexShadowError::TitleSearchOwnerNative),
            );
        }
        assert_eq!(reject_owner_title_search(None), Ok(()));
        assert_eq!(reject_owner_title_search(Some("  ")), Ok(()));
        owner.search = Some("needle".to_owned());
        assert_eq!(
            build_product_storefront_index_shadow_query(
                Uuid::new_v4(),
                "fi",
                "en",
                Some(Uuid::new_v4()),
                &owner,
                owner.category_id.map(|category_id| vec![category_id]),
                vec![attribute_term()],
            ),
            Err(ProductStorefrontIndexShadowError::TitleSearchOwnerNative)
        );
    }
}
