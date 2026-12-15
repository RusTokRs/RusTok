use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_index::IndexQueryPage;
use rustok_product::{
    ProductStorefrontTagHydration, StorefrontProductCardDetails,
    StorefrontProductCardDetailsRequest, StorefrontProductList, StorefrontProductListQuery,
};
use thiserror::Error;
use tokio::time::timeout;
use uuid::Uuid;

use super::storefront_projection::{
    ProductStorefrontIndexCardDifference, compare_storefront_card_payload,
};
use super::{
    ProductStorefrontIndexPublicProjectionError, ProductStorefrontIndexServingBudgetDecision,
    ProductStorefrontIndexShadowComparison, ProductStorefrontIndexShadowExecutor,
    ProductStorefrontIndexShadowProjectionError, ProductStorefrontIndexTagHydrationError,
    project_product_storefront_index_page,
};

use super::storefront_shadow_executor::{
    compare_owner_and_index, product_storefront_card_details_request,
};

#[derive(Debug)]
pub(crate) struct ProductStorefrontIndexBudgetedExecution {
    /// Already-successful authoritative owner result. Budgeted projection can never replace it.
    pub(crate) authoritative: StorefrontProductList,
    pub(crate) projected: Result<IndexQueryPage, ProductStorefrontIndexBudgetedProjectionError>,
    pub(crate) public_projected:
        Option<Result<IndexQueryPage, ProductStorefrontIndexPublicProjectionError>>,
    pub(crate) tag_hydration: Option<
        Result<ProductStorefrontTagHydration, ProductStorefrontIndexBudgetedTagHydrationError>,
    >,
    pub(crate) card_details: Option<
        Result<Vec<StorefrontProductCardDetails>, ProductStorefrontIndexBudgetedCardDetailsError>,
    >,
    pub(crate) card_parity: Option<Result<(), ProductStorefrontIndexCardDifference>>,
    pub(crate) comparison: Option<ProductStorefrontIndexShadowComparison>,
    pub(crate) index_execution_budget_ms: u64,
    pub(crate) tag_hydration_budget_ms: u64,
    pub(crate) card_details_budget_ms: u64,
    pub(crate) safety_margin_ms: u64,
}

#[derive(Debug, Error)]
pub(crate) enum ProductStorefrontIndexBudgetedStartError {
    #[error(
        "Product Storefront budgeted projection requires an eligible serving-budget decision: {0:?}"
    )]
    BudgetNotEligible(ProductStorefrontIndexServingBudgetDecision),
}

#[derive(Debug, Error)]
pub(crate) enum ProductStorefrontIndexBudgetedProjectionError {
    #[error("Product Storefront projected Index phase exceeded its {budget_ms} ms budget")]
    TimedOut { budget_ms: u64 },
    #[error(transparent)]
    Projection(#[from] ProductStorefrontIndexShadowProjectionError),
}

#[derive(Debug, Error)]
pub(crate) enum ProductStorefrontIndexBudgetedTagHydrationError {
    #[error("Product Storefront tag hydration phase exceeded its {budget_ms} ms budget")]
    TimedOut { budget_ms: u64 },
    #[error(transparent)]
    Hydration(#[from] ProductStorefrontIndexTagHydrationError),
}

#[derive(Debug, Error)]
pub(crate) enum ProductStorefrontIndexBudgetedCardDetailsError {
    #[error("Product Storefront card details phase exceeded its {budget_ms} ms budget")]
    TimedOut { budget_ms: u64 },
    #[error(transparent)]
    Owner(#[from] PortError),
}

/// Post-owner projected phases consumed by the budgeted adapter.
///
/// Production uses `ProductStorefrontIndexShadowExecutor`. The trait exists so retained tests can exercise
/// the real budget/timeout wrapper deterministically without PostgreSQL or a synthetic shared Index runtime.
#[async_trait]
pub(crate) trait ProductStorefrontIndexProjectionPhases: Send + Sync {
    async fn execute_projected(
        &self,
        context: PortContext,
        fallback_locale: String,
        public_channel_slug: Option<String>,
        public_channel_id: Option<Uuid>,
        query: StorefrontProductListQuery,
    ) -> Result<IndexQueryPage, ProductStorefrontIndexShadowProjectionError>;

    async fn hydrate_projected_card_details(
        &self,
        context: PortContext,
        request: StorefrontProductCardDetailsRequest,
        page: &IndexQueryPage,
    ) -> Result<Vec<StorefrontProductCardDetails>, PortError>;

    async fn hydrate_projected_tags(
        &self,
        context: PortContext,
        fallback_locale: String,
        projected: &IndexQueryPage,
    ) -> Result<ProductStorefrontTagHydration, ProductStorefrontIndexTagHydrationError>;
}

#[async_trait]
impl ProductStorefrontIndexProjectionPhases for ProductStorefrontIndexShadowExecutor {
    async fn execute_projected(
        &self,
        context: PortContext,
        fallback_locale: String,
        public_channel_slug: Option<String>,
        public_channel_id: Option<Uuid>,
        query: StorefrontProductListQuery,
    ) -> Result<IndexQueryPage, ProductStorefrontIndexShadowProjectionError> {
        // Give PostgreSQL time to report the timeout and the transaction to
        // roll back before the outer caller guard drops this future.
        let budget_ms = context.deadline_ms.unwrap_or(0);
        let rollback_margin_ms = (budget_ms / 4).clamp(1, 25);
        let now = Instant::now();
        let deadline = now
            .checked_add(Duration::from_millis(
                budget_ms.saturating_sub(rollback_margin_ms),
            ))
            .unwrap_or(now);
        ProductStorefrontIndexShadowExecutor::execute_projected_before(
            self,
            context,
            fallback_locale,
            public_channel_slug,
            public_channel_id,
            query,
            Some(deadline),
        )
        .await
    }

    async fn hydrate_projected_card_details(
        &self,
        context: PortContext,
        request: StorefrontProductCardDetailsRequest,
        page: &IndexQueryPage,
    ) -> Result<Vec<StorefrontProductCardDetails>, PortError> {
        ProductStorefrontIndexShadowExecutor::hydrate_projected_card_details(
            self, context, request, page,
        )
        .await
    }

    async fn hydrate_projected_tags(
        &self,
        context: PortContext,
        fallback_locale: String,
        projected: &IndexQueryPage,
    ) -> Result<ProductStorefrontTagHydration, ProductStorefrontIndexTagHydrationError> {
        ProductStorefrontIndexShadowExecutor::hydrate_projected_tags(
            self,
            context,
            fallback_locale,
            projected,
        )
        .await
    }
}

/// Non-serving executor for an already-authoritative Product Storefront page.
///
/// The caller must first produce the authoritative owner result and classify the post-owner remaining budget.
/// This adapter accepts only `Eligible` phase limits. It narrows Product port contexts to those phase budgets
/// and applies outer Tokio timeouts so local and external selected capabilities cannot create an unbounded tail.
/// Mounted Storefront does not call this adapter.
#[derive(Clone)]
pub(crate) struct ProductStorefrontIndexBudgetedProjectionExecutor {
    phases: Arc<dyn ProductStorefrontIndexProjectionPhases>,
}

impl ProductStorefrontIndexBudgetedProjectionExecutor {
    pub(crate) fn new(shadow: ProductStorefrontIndexShadowExecutor) -> Self {
        Self {
            phases: Arc::new(shadow),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StorefrontBudgetedExecutionParams {
    pub context: PortContext,
    pub fallback_locale: String,
    pub public_channel_slug: Option<String>,
    pub public_channel_id: Option<Uuid>,
    pub query: StorefrontProductListQuery,
    pub decision: ProductStorefrontIndexServingBudgetDecision,
}

impl ProductStorefrontIndexBudgetedProjectionExecutor {
    #[cfg(test)]
    pub(crate) fn from_phases(phases: Arc<dyn ProductStorefrontIndexProjectionPhases>) -> Self {
        Self { phases }
    }

    pub(crate) async fn execute_after_owner(
        &self,
        authoritative: StorefrontProductList,
        params: StorefrontBudgetedExecutionParams,
    ) -> Result<ProductStorefrontIndexBudgetedExecution, ProductStorefrontIndexBudgetedStartError>
    {
        let decision = params.decision;
        let (
            index_execution_budget_ms,
            tag_hydration_budget_ms,
            card_details_budget_ms,
            safety_margin_ms,
        ) = match decision {
            ProductStorefrontIndexServingBudgetDecision::Eligible {
                index_execution_ms,
                tag_hydration_ms,
                card_details_ms,
                safety_margin_ms,
            } => (
                index_execution_ms,
                tag_hydration_ms,
                card_details_ms,
                safety_margin_ms,
            ),
            other => {
                return Err(ProductStorefrontIndexBudgetedStartError::BudgetNotEligible(
                    other,
                ));
            }
        };

        let fallback_locale = params.fallback_locale.clone();
        let public_channel = params.public_channel_slug.clone();
        let details_request = product_storefront_card_details_request(
            params.public_channel_slug.as_deref(),
            &fallback_locale,
            &params.query,
        );
        let mut index_context = params.context.clone();
        index_context.deadline_ms = Some(index_execution_budget_ms);
        let projected = match timeout(
            Duration::from_millis(index_execution_budget_ms),
            self.phases.execute_projected(
                index_context,
                params.fallback_locale,
                params.public_channel_slug,
                params.public_channel_id,
                params.query,
            ),
        )
        .await
        {
            Ok(result) => result.map_err(ProductStorefrontIndexBudgetedProjectionError::Projection),
            Err(_) => Err(ProductStorefrontIndexBudgetedProjectionError::TimedOut {
                budget_ms: index_execution_budget_ms,
            }),
        };

        let public_projected = projected
            .as_ref()
            .ok()
            .cloned()
            .map(project_product_storefront_index_page);

        let tag_hydration = match projected.as_ref() {
            Ok(projected) => {
                let mut tag_context = params.context.clone();
                tag_context.channel.clone_from(&public_channel);
                tag_context.deadline_ms = Some(tag_hydration_budget_ms);
                Some(
                    match timeout(
                        Duration::from_millis(tag_hydration_budget_ms),
                        self.phases
                            .hydrate_projected_tags(tag_context, fallback_locale, projected),
                    )
                    .await
                    {
                        Ok(result) => result
                            .map_err(ProductStorefrontIndexBudgetedTagHydrationError::Hydration),
                        Err(_) => Err(ProductStorefrontIndexBudgetedTagHydrationError::TimedOut {
                            budget_ms: tag_hydration_budget_ms,
                        }),
                    },
                )
            }
            Err(_) => None,
        };

        let card_details = match (public_projected.as_ref(), details_request) {
            (Some(Ok(page)), Some(request)) => {
                let mut details_context = params.context;
                details_context.deadline_ms = Some(card_details_budget_ms);
                Some(
                    match timeout(
                        Duration::from_millis(card_details_budget_ms),
                        self.phases
                            .hydrate_projected_card_details(details_context, request, page),
                    )
                    .await
                    {
                        Ok(result) => {
                            result.map_err(ProductStorefrontIndexBudgetedCardDetailsError::Owner)
                        }
                        Err(_) => Err(ProductStorefrontIndexBudgetedCardDetailsError::TimedOut {
                            budget_ms: card_details_budget_ms,
                        }),
                    },
                )
            }
            _ => None,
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

        Ok(ProductStorefrontIndexBudgetedExecution {
            authoritative,
            projected,
            public_projected,
            tag_hydration,
            card_details,
            card_parity,
            comparison,
            index_execution_budget_ms,
            tag_hydration_budget_ms,
            card_details_budget_ms,
            safety_margin_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use rustok_index::IndexValue;

    use super::*;

    #[test]
    fn noneligible_decision_is_representable_without_starting_projection() {
        let error = ProductStorefrontIndexBudgetedStartError::BudgetNotEligible(
            ProductStorefrontIndexServingBudgetDecision::OwnerNativeInsufficientBudget {
                required_ms: 140,
                remaining_ms: 139,
            },
        );
        assert!(
            error
                .to_string()
                .contains("requires an eligible serving-budget decision")
        );
    }

    #[test]
    fn comparison_contract_still_uses_raw_identity_count_and_boundary() {
        let entity_id = Uuid::new_v4();
        let authoritative = StorefrontProductList {
            applied_brand_id: None,
            applied_tag_id: None,
            applied_price_filter: None,
            price_filter_available: None,
            items: vec![rustok_product::StorefrontProductListItem {
                id: entity_id,
                status: rustok_product::ProductStatus::Active,
                title: "Covered product".to_owned(),
                handle: "covered-product".to_owned(),
                seller_id: None,
                vendor: None,
                product_type: None,
                tags: Vec::new(),
                primary_image: None,
                price_from: None,
                created_at: chrono::Utc::now(),
                published_at: None,
            }],
            total: 1,
            page: 1,
            per_page: 12,
            has_next: false,
        };
        let projected = IndexQueryPage {
            items: vec![rustok_index::IndexQueryItem {
                entity_id,
                relations: Vec::new(),
                fields: vec![rustok_index::IndexProjectedValue {
                    path: rustok_index::FieldPath::new(
                        rustok_index::FieldName::new("title").unwrap(),
                    ),
                    value: IndexValue::Null,
                }],
                nested_relations: Vec::new(),
            }],
            exact_count: Some(1),
            has_more: false,
            next_cursor: None,
        };
        assert!(compare_owner_and_index(&authoritative, &projected).is_match());
    }
}
