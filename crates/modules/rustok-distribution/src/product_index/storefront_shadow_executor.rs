use std::{
    future::Future,
    time::{Duration, Instant},
};

use thiserror::Error;
use tokio::time::timeout_at;
use uuid::Uuid;

use rustok_api::{PortContext, PortError};
use rustok_index::{
    IndexQueryExecutionError, IndexQueryPage, IndexQueryPort, SharedIndexQueryRuntime,
};
use rustok_product::{
    FilteredPublishedProductsRequest, ProductCatalogReadRuntime,
    ProductStorefrontAttributeFilterResolutionRequest, ProductStorefrontCatalogListRuntime,
    ProductStorefrontTagHydration, ProductStorefrontTagHydrationRequest,
    StorefrontProductCardDetails, StorefrontProductCardDetailsRequest, StorefrontProductList,
    StorefrontProductListQuery,
};

use super::storefront_projection::{
    ProductStorefrontIndexCardDifference, compare_storefront_card_payload,
};
use super::{
    ProductStorefrontIndexPublicProjectionError, ProductStorefrontIndexShadowError,
    build_product_storefront_index_shadow_query, project_product_storefront_index_page,
};

const MAX_INDEX_OFFSET_DEPTH: u64 = 10_000;

/// Non-serving Product Storefront parity execution result.
///
/// The authoritative owner result is always produced first. `projected` retains the raw generic Index page
/// for identity/count evidence. `public_projected` validates Product title/handle coverage on that page.
/// `tag_hydration` is a separate Product-owned post-page read keyed only by identities from the raw Index page.
#[derive(Debug)]
pub(crate) struct ProductStorefrontIndexShadowExecution {
    pub(crate) authoritative: StorefrontProductList,
    pub(crate) projected: Result<IndexQueryPage, ProductStorefrontIndexShadowProjectionError>,
    pub(crate) public_projected:
        Option<Result<IndexQueryPage, ProductStorefrontIndexPublicProjectionError>>,
    pub(crate) tag_hydration:
        Option<Result<ProductStorefrontTagHydration, ProductStorefrontIndexTagHydrationError>>,
    /// Owner media and prices, measured separately from the budgeted tag phase.
    pub(crate) card_details: Option<Result<Vec<StorefrontProductCardDetails>, PortError>>,
    pub(crate) card_parity: Option<Result<(), ProductStorefrontIndexCardDifference>>,
    pub(crate) comparison: Option<ProductStorefrontIndexShadowComparison>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProductStorefrontIndexShadowComparison {
    pub(crate) identities_match: bool,
    pub(crate) exact_count_matches: bool,
    pub(crate) has_more_matches: bool,
}

impl ProductStorefrontIndexShadowComparison {
    /// Raw shape only: equal identities and counts do not prove card fidelity.
    pub(crate) fn is_match(self) -> bool {
        self.identities_match && self.exact_count_matches && self.has_more_matches
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProductStorefrontIndexChannelScopeDecision {
    ShadowEligible { public_channel_id: Uuid },
    OwnerNativeChannelLess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProductStorefrontIndexPageScopeDecision {
    ShadowEligible { offset: u64 },
    OwnerNativeDeepPage { offset: u64 },
}

#[derive(Debug, Error)]
pub(crate) enum ProductStorefrontIndexShadowProjectionError {
    #[error("Product Storefront shadow attribute-filter capability is unavailable")]
    AttributeFilterReadPortUnavailable,
    #[error("Product Storefront shadow category-read capability is unavailable")]
    CategoryReadPortUnavailable,
    #[error("Product Storefront shadow request tenant identity is invalid")]
    InvalidTenant,
    #[error(
        "Product Storefront channel-less requests remain owner-native for the current Index key-4 contract"
    )]
    ChannelLessOwnerNative,
    #[error(
        "Product Storefront deep page at offset {offset} remains owner-native beyond the Index offset bound"
    )]
    DeepPageOwnerNative { offset: u64 },
    #[error("Product Storefront shadow requires a trusted public channel slug/id pair")]
    PublicChannelIdentityUnavailable,
    #[error("Product Storefront shadow attribute-filter owner resolution failed: {0}")]
    AttributeFilterResolution(PortError),
    #[error("Product Storefront shadow category owner resolution failed: {0}")]
    CategoryResolution(PortError),
    #[error(transparent)]
    QueryBuild(#[from] ProductStorefrontIndexShadowError),
    #[error(transparent)]
    Index(#[from] IndexQueryExecutionError),
}

#[derive(Debug, Error)]
pub(crate) enum ProductStorefrontIndexTagHydrationError {
    #[error("Product Storefront tag hydration capability is unavailable")]
    TagReadPortUnavailable,
    #[error("Product Storefront tag hydration owner read failed: {0}")]
    Owner(PortError),
}

pub(crate) fn product_storefront_card_details_request(
    public_channel_slug: Option<&str>,
    fallback_locale: &str,
    query: &StorefrontProductListQuery,
) -> Option<StorefrontProductCardDetailsRequest> {
    public_channel_slug.map(|slug| StorefrontProductCardDetailsRequest {
        product_ids: Vec::new(),
        fallback_locale: Some(fallback_locale.to_owned()),
        public_channel_slug: slug.to_owned(),
        currency_code: query.currency_code.clone(),
    })
}

pub(crate) fn classify_product_storefront_index_channel_scope(
    public_channel_slug: Option<&str>,
    public_channel_id: Option<Uuid>,
) -> Result<ProductStorefrontIndexChannelScopeDecision, ProductStorefrontIndexShadowProjectionError>
{
    let public_channel_slug = public_channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty());
    match (public_channel_slug, public_channel_id) {
        (None, None) => Ok(ProductStorefrontIndexChannelScopeDecision::OwnerNativeChannelLess),
        (Some(_), Some(public_channel_id)) if !public_channel_id.is_nil() => {
            Ok(ProductStorefrontIndexChannelScopeDecision::ShadowEligible { public_channel_id })
        }
        _ => Err(ProductStorefrontIndexShadowProjectionError::PublicChannelIdentityUnavailable),
    }
}

pub(crate) fn classify_product_storefront_index_page_scope(
    query: &StorefrontProductListQuery,
) -> Result<ProductStorefrontIndexPageScopeDecision, ProductStorefrontIndexShadowProjectionError> {
    if query.page == 0 || query.per_page == 0 || query.per_page > 48 {
        return Err(ProductStorefrontIndexShadowError::InvalidPagination.into());
    }
    let offset = query
        .page
        .checked_sub(1)
        .and_then(|page| page.checked_mul(query.per_page))
        .ok_or(ProductStorefrontIndexShadowError::InvalidPagination)?;
    if offset > MAX_INDEX_OFFSET_DEPTH {
        Ok(ProductStorefrontIndexPageScopeDecision::OwnerNativeDeepPage { offset })
    } else {
        Ok(ProductStorefrontIndexPageScopeDecision::ShadowEligible { offset })
    }
}

/// Owner-first, non-serving Product Storefront shadow executor.
///
/// All enrichment happens only after a successful raw Index page. Product public field validation and
/// Product-owned tag hydration are retained separately; neither can change raw Index identity/order/count.
#[derive(Clone)]
pub(crate) struct ProductStorefrontIndexShadowExecutor {
    product: ProductCatalogReadRuntime,
    direct: ProductStorefrontCatalogListRuntime,
    index: SharedIndexQueryRuntime,
}

impl ProductStorefrontIndexShadowExecutor {
    pub(crate) fn new(product: ProductCatalogReadRuntime, index: SharedIndexQueryRuntime) -> Self {
        let direct = super::compose_product_storefront_catalog_list(&product);
        Self {
            product,
            direct,
            index,
        }
    }

    pub(crate) async fn execute(
        &self,
        context: PortContext,
        fallback_locale: String,
        public_channel_slug: Option<String>,
        public_channel_id: Option<Uuid>,
        query: StorefrontProductListQuery,
    ) -> Result<ProductStorefrontIndexShadowExecution, PortError> {
        // This isolated harness receives the trusted fixture channel separately.
        let context = PortContext {
            channel: public_channel_slug.clone(),
            ..context
        };
        let authoritative = self
            .direct
            .list_filtered_published_products(
                context.clone(),
                FilteredPublishedProductsRequest {
                    brand_id: None,
                    locale: Some(context.locale.clone()),
                    fallback_locale: Some(fallback_locale.clone()),
                    public_channel_slug: public_channel_slug.clone(),
                    query: query.clone(),
                },
            )
            .await?;

        let details_request = product_storefront_card_details_request(
            public_channel_slug.as_deref(),
            &fallback_locale,
            &query,
        );
        let projected = self
            .execute_projected(
                context.clone(),
                fallback_locale.clone(),
                public_channel_slug,
                public_channel_id,
                query,
            )
            .await;
        let public_projected = projected
            .as_ref()
            .ok()
            .cloned()
            .map(project_product_storefront_index_page);
        let card_details = match (public_projected.as_ref(), details_request) {
            (Some(Ok(page)), Some(request)) => Some(
                self.hydrate_projected_card_details(context.clone(), request, page)
                    .await,
            ),
            _ => None,
        };
        let tag_hydration = match projected.as_ref() {
            Ok(projected) => Some(
                self.hydrate_projected_tags(context, fallback_locale, projected)
                    .await,
            ),
            Err(_) => None,
        };
        let comparison = projected
            .as_ref()
            .ok()
            .map(|projected| compare_owner_and_index(&authoritative, projected));

        let card_parity = comparison.map(|raw| {
            compare_storefront_card_payload(
                &authoritative,
                raw,
                public_projected
                    .as_ref()
                    .and_then(|page| page.as_ref().ok()),
                tag_hydration.as_ref().and_then(|tags| tags.as_ref().ok()),
                card_details
                    .as_ref()
                    .and_then(|details| details.as_ref().ok())
                    .map(Vec::as_slice),
            )
        });

        Ok(ProductStorefrontIndexShadowExecution {
            authoritative,
            projected,
            public_projected,
            tag_hydration,
            card_details,
            card_parity,
            comparison,
        })
    }

    pub(crate) async fn hydrate_projected_card_details(
        &self,
        context: PortContext,
        mut request: StorefrontProductCardDetailsRequest,
        page: &IndexQueryPage,
    ) -> Result<Vec<StorefrontProductCardDetails>, PortError> {
        request.product_ids = page.items.iter().map(|row| row.entity_id).collect();
        let expected = request.product_ids.clone();
        let details = self
            .product
            .read_port()
            .load_storefront_product_card_details(context, request)
            .await?;
        if details.iter().map(|card| card.product_id).eq(expected) {
            Ok(details)
        } else {
            Err(PortError::invariant_violation(
                "product.storefront_card_details_identity_mismatch",
                "card details did not match the selected page",
            ))
        }
    }

    pub(crate) async fn hydrate_projected_tags(
        &self,
        context: PortContext,
        fallback_locale: String,
        projected: &IndexQueryPage,
    ) -> Result<ProductStorefrontTagHydration, ProductStorefrontIndexTagHydrationError> {
        let tag_read = self
            .product
            .storefront_tag_read_port()
            .ok_or(ProductStorefrontIndexTagHydrationError::TagReadPortUnavailable)?;
        let product_ids = projected
            .items
            .iter()
            .map(|item| item.entity_id)
            .collect::<Vec<_>>();
        tag_read
            .hydrate_storefront_product_tags(
                context,
                ProductStorefrontTagHydrationRequest {
                    product_ids,
                    fallback_locale,
                },
            )
            .await
            .map_err(ProductStorefrontIndexTagHydrationError::Owner)
    }

    pub(crate) async fn execute_projected(
        &self,
        context: PortContext,
        fallback_locale: String,
        public_channel_slug: Option<String>,
        public_channel_id: Option<Uuid>,
        query: StorefrontProductListQuery,
    ) -> Result<IndexQueryPage, ProductStorefrontIndexShadowProjectionError> {
        self.execute_projected_before(
            context,
            fallback_locale,
            public_channel_slug,
            public_channel_id,
            query,
            None,
        )
        .await
    }

    pub(crate) async fn execute_projected_before(
        &self,
        context: PortContext,
        fallback_locale: String,
        public_channel_slug: Option<String>,
        public_channel_id: Option<Uuid>,
        query: StorefrontProductListQuery,
        deadline: Option<Instant>,
    ) -> Result<IndexQueryPage, ProductStorefrontIndexShadowProjectionError> {
        let public_channel_id = match classify_product_storefront_index_channel_scope(
            public_channel_slug.as_deref(),
            public_channel_id,
        )? {
            ProductStorefrontIndexChannelScopeDecision::ShadowEligible { public_channel_id } => {
                public_channel_id
            }
            ProductStorefrontIndexChannelScopeDecision::OwnerNativeChannelLess => {
                return Err(ProductStorefrontIndexShadowProjectionError::ChannelLessOwnerNative);
            }
        };
        match classify_product_storefront_index_page_scope(&query)? {
            ProductStorefrontIndexPageScopeDecision::ShadowEligible { .. } => {}
            ProductStorefrontIndexPageScopeDecision::OwnerNativeDeepPage { offset } => {
                return Err(
                    ProductStorefrontIndexShadowProjectionError::DeepPageOwnerNative { offset },
                );
            }
        }
        super::storefront_shadow::reject_owner_title_search(query.search.as_deref())?;
        super::storefront_shadow::reject_owner_tag_filter(query.tag_id)?;
        super::storefront_shadow::reject_owner_price_filter(query.price_filter.as_ref())?;
        let tenant_id = Uuid::parse_str(context.tenant_id.as_str())
            .map_err(|_| ProductStorefrontIndexShadowProjectionError::InvalidTenant)?;
        let has_owner_predicates =
            query.category_id.is_some() || !query.attribute_filters.is_empty();
        let context_deadline = context.deadline_ms.and_then(|budget| {
            Instant::now().checked_add(Duration::from_millis(budget.min(30_000)))
        });
        let predicate_deadline = deadline.into_iter().chain(context_deadline).min();
        // Require only the capabilities needed for the selected filters. Neither
        // missing owners nor an RPC error may become an unrestricted Index query.
        let category_subtree = if let Some(root) = query.category_id {
            let port = self
                .product
                .storefront_category_read_port()
                .ok_or(ProductStorefrontIndexShadowProjectionError::CategoryReadPortUnavailable)?;
            Some(
                resolve_owner_predicate(context.clone(), predicate_deadline, |scoped| async move {
                    port.resolve_storefront_category_subtree(scoped, root).await
                })
                .await
                .map_err(ProductStorefrontIndexShadowProjectionError::CategoryResolution)?,
            )
        } else {
            None
        };
        let resolved = if query.attribute_filters.is_empty() {
            Vec::new()
        } else {
            let scoped = PortContext {
                channel: public_channel_slug,
                ..context.clone()
            };
            let request = ProductStorefrontAttributeFilterResolutionRequest {
                fallback_locale: fallback_locale.clone(),
                filters: query.attribute_filters.clone(),
            };
            let port = self.product.storefront_attribute_filter_read_port().ok_or(
                ProductStorefrontIndexShadowProjectionError::AttributeFilterReadPortUnavailable,
            )?;
            resolve_owner_predicate(scoped, predicate_deadline, |scoped| async move {
                port.resolve_storefront_attribute_filters(scoped, request)
                    .await
            })
            .await
            .map_err(ProductStorefrontIndexShadowProjectionError::AttributeFilterResolution)?
        };
        let index_query = build_product_storefront_index_shadow_query(
            tenant_id,
            context.locale.as_str(),
            fallback_locale.as_str(),
            Some(public_channel_id),
            &query,
            category_subtree,
            resolved,
        )?;
        let index_deadline = if has_owner_predicates {
            predicate_deadline
        } else {
            deadline
        };
        let page = match index_deadline {
            Some(deadline) => {
                self.index
                    .execute_localized_query_before(index_query, deadline)
                    .await
            }
            None => self.index.execute_localized_query(index_query).await,
        };
        page.map_err(ProductStorefrontIndexShadowProjectionError::Index)
    }
}

// Forward only the remaining budget and enforce it locally even if the selected
// provider does not honor the duration carried in its PortContext.
async fn resolve_owner_predicate<T, Fut>(
    context: PortContext,
    deadline: Option<Instant>,
    resolve: impl FnOnce(PortContext) -> Fut,
) -> Result<T, PortError>
where
    Fut: Future<Output = Result<T, PortError>>,
{
    let now = Instant::now();
    let deadline = deadline.unwrap_or(now);
    let context = context.with_deadline(deadline.saturating_duration_since(now));
    context.require_read_semantics()?;

    let timed_out = || {
        PortError::timeout(
            "product.storefront_index_predicate_timeout",
            "Product predicate resolution exceeded the Index comparison budget",
        )
    };
    let result = timeout_at(deadline.into(), resolve(context))
        .await
        .map_err(|_| timed_out())?;
    // A provider can become ready in the same poll as the timer.
    if Instant::now() >= deadline {
        return Err(timed_out());
    }
    result
}

pub(crate) fn compare_owner_and_index(
    authoritative: &StorefrontProductList,
    projected: &IndexQueryPage,
) -> ProductStorefrontIndexShadowComparison {
    let authoritative_ids = authoritative
        .items
        .iter()
        .map(|item| item.id)
        .collect::<Vec<_>>();
    let projected_ids = projected
        .items
        .iter()
        .map(|item| item.entity_id)
        .collect::<Vec<_>>();
    ProductStorefrontIndexShadowComparison {
        identities_match: authoritative_ids == projected_ids,
        exact_count_matches: projected.exact_count == Some(authoritative.total),
        has_more_matches: projected.has_more == authoritative.has_next,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn predicate_context() -> PortContext {
        PortContext::new(
            Uuid::new_v4().to_string(),
            rustok_api::PortActor::service("storefront-shadow-test"),
            "en",
            "predicate-budget",
        )
        .with_deadline(Duration::from_secs(30))
    }

    #[tokio::test]
    async fn expired_predicate_budget_never_dispatches() {
        let result = resolve_owner_predicate(
            predicate_context(),
            Some(Instant::now()),
            |_| -> std::future::Ready<Result<(), PortError>> {
                panic!("an expired budget must not invoke the owner")
            },
        )
        .await;
        assert_eq!(result.unwrap_err().kind, rustok_api::PortErrorKind::Timeout);
    }

    #[tokio::test]
    async fn predicate_budget_bounds_a_provider_that_never_completes() {
        let deadline = Instant::now() + Duration::from_millis(100);
        let result = resolve_owner_predicate(predicate_context(), Some(deadline), |scoped| {
            assert!(matches!(scoped.deadline_ms, Some(1..=100)));
            std::future::pending::<Result<(), PortError>>()
        })
        .await;
        assert_eq!(
            result.unwrap_err().code,
            "product.storefront_index_predicate_timeout"
        );
    }

    #[test]
    fn comparison_requires_identity_order_count_and_page_boundary() {
        let authoritative = StorefrontProductList {
            applied_brand_id: None,
            applied_tag_id: None,
            applied_price_filter: None,
            price_filter_available: None,
            items: Vec::new(),
            total: 0,
            page: 1,
            per_page: 12,
            has_next: false,
        };
        let projected = IndexQueryPage {
            items: Vec::new(),
            exact_count: Some(0),
            has_more: false,
            next_cursor: None,
        };
        let comparison = compare_owner_and_index(&authoritative, &projected);
        assert!(comparison.is_match());
    }

    #[test]
    fn channel_scope_distinguishes_owner_native_channel_less_from_invalid_identity() {
        assert_eq!(
            classify_product_storefront_index_channel_scope(None, None).unwrap(),
            ProductStorefrontIndexChannelScopeDecision::OwnerNativeChannelLess
        );
        let channel_id = Uuid::new_v4();
        assert_eq!(
            classify_product_storefront_index_channel_scope(Some(" web "), Some(channel_id))
                .unwrap(),
            ProductStorefrontIndexChannelScopeDecision::ShadowEligible {
                public_channel_id: channel_id
            }
        );
        assert!(matches!(
            classify_product_storefront_index_channel_scope(Some("web"), None),
            Err(ProductStorefrontIndexShadowProjectionError::PublicChannelIdentityUnavailable)
        ));
    }

    #[test]
    fn page_scope_distinguishes_shallow_from_owner_native_deep_pages() {
        let shallow = StorefrontProductListQuery::default().with_pagination(209, 48);
        assert_eq!(
            classify_product_storefront_index_page_scope(&shallow).unwrap(),
            ProductStorefrontIndexPageScopeDecision::ShadowEligible { offset: 9_984 }
        );

        let deep = StorefrontProductListQuery::default().with_pagination(210, 48);
        assert_eq!(
            classify_product_storefront_index_page_scope(&deep).unwrap(),
            ProductStorefrontIndexPageScopeDecision::OwnerNativeDeepPage { offset: 10_032 }
        );
    }

    #[test]
    fn shadow_execution_retains_public_projection_and_tag_hydration_layers() {
        let authoritative = StorefrontProductList {
            applied_brand_id: None,
            applied_tag_id: None,
            applied_price_filter: None,
            price_filter_available: None,
            items: Vec::new(),
            total: 0,
            page: 1,
            per_page: 12,
            has_next: false,
        };
        let projected = IndexQueryPage {
            items: Vec::new(),
            exact_count: Some(0),
            has_more: false,
            next_cursor: None,
        };
        let execution = ProductStorefrontIndexShadowExecution {
            authoritative,
            projected: Ok(projected.clone()),
            public_projected: Some(Ok(projected)),
            card_details: None,
            card_parity: None,
            tag_hydration: Some(Ok(ProductStorefrontTagHydration { items: Vec::new() })),
            comparison: Some(ProductStorefrontIndexShadowComparison {
                identities_match: true,
                exact_count_matches: true,
                has_more_matches: true,
            }),
        };
        assert!(execution.projected.is_ok());
        assert!(execution.public_projected.as_ref().unwrap().is_ok());
        assert!(execution.tag_hydration.as_ref().unwrap().is_ok());
        assert!(execution.comparison.unwrap().is_match());
    }
}
