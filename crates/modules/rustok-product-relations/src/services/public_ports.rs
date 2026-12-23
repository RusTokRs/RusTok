//! Owner implementations of the portable Relations boundary.
use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_pricing_ports::PricingReadPort;
use rustok_product_ports::ProductCatalogReadPort;
use rustok_product_relations_ports::*;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ProductRelationCommandContext, ProductRelationCommandError, ProductRelationService,
    ProductRelationsPort, relation_command_error,
    storefront::{
        attach_effective_recommendation_prices, read_product_recommendations, read_related_products,
    },
};

fn tenant(context: &PortContext) -> Result<Uuid, PortError> {
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "product_relation.tenant_invalid",
                "Product relation tenant is invalid",
            )
        })
}

fn deadline(context: &PortContext, policy: PortCallPolicy) -> Result<Duration, PortError> {
    context.require_policy(policy)?;
    let ms = context.deadline_ms.unwrap_or_default();
    if !(1..=30_000).contains(&ms) {
        return Err(PortError::validation(
            "product_relation.deadline_invalid",
            "Product relation deadline must be bounded",
        ));
    }
    Ok(Duration::from_millis(ms))
}

fn write_context(context: &PortContext) -> Result<ProductRelationCommandContext<'_>, PortError> {
    let tenant_id = tenant(context)?;
    let actor_id = if context.actor.kind == PortActorKind::User {
        Some(
            Uuid::parse_str(&context.actor.id)
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(|| {
                    PortError::validation(
                        "product_relation.actor_invalid",
                        "Product relation actor is invalid",
                    )
                })?,
        )
    } else {
        None
    };
    let key = context
        .idempotency_key
        .as_deref()
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| {
            PortError::validation(
                "product_relation.key_required",
                "Product relation command identity is required",
            )
        })?;
    Ok(ProductRelationCommandContext::new(tenant_id, actor_id, key))
}

fn command_error(error: ProductRelationCommandError) -> PortError {
    match error {
        ProductRelationCommandError::Domain(error) => relation_command_error(&error),
        ProductRelationCommandError::Receipt(error) => error,
    }
}

async fn command<T>(
    budget: Duration,
    future: impl std::future::Future<Output = Result<T, ProductRelationCommandError>>,
) -> Result<T, PortError> {
    tokio::time::timeout(budget, future)
        .await
        .map_err(|_| {
            PortError::timeout(
                "product_relation.command_timeout",
                "Product relation command outcome is unknown; retry with the same identity",
            )
        })?
        .map_err(command_error)
}

#[async_trait]
impl ProductRelationsWritePort for ProductRelationService {
    async fn create_relation(
        &self,
        context: PortContext,
        input: CreateProductRelationInput,
    ) -> Result<ProductRelationDto, PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.create_relation_idempotent(write_context(&context)?, input),
        )
        .await
    }
    async fn update_relation(
        &self,
        context: PortContext,
        relation_id: Uuid,
        input: UpdateProductRelationInput,
    ) -> Result<ProductRelationDto, PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.update_relation_idempotent(write_context(&context)?, relation_id, input),
        )
        .await
    }
    async fn delete_relation(
        &self,
        context: PortContext,
        relation_id: Uuid,
    ) -> Result<(), PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.delete_relation_idempotent(write_context(&context)?, relation_id),
        )
        .await
    }
    async fn reorder_relations(
        &self,
        context: PortContext,
        input: ReorderProductRelationsInput,
    ) -> Result<Vec<ProductRelationDto>, PortError> {
        let budget = deadline(&context, PortCallPolicy::write())?;
        command(
            budget,
            self.reorder_relations_idempotent(write_context(&context)?, input),
        )
        .await
    }
}

/// Native owner reader composed once with the selected Product and optional
/// Pricing providers. Administration does not require either foreign reader.
pub struct ProductRelationsReadRuntime {
    db: DatabaseConnection,
    catalog: Option<Arc<dyn ProductCatalogReadPort>>,
    pricing: Option<Arc<dyn PricingReadPort>>,
}

impl ProductRelationsReadRuntime {
    pub fn new(
        db: DatabaseConnection,
        catalog: Option<Arc<dyn ProductCatalogReadPort>>,
        pricing: Option<Arc<dyn PricingReadPort>>,
    ) -> Self {
        Self {
            db,
            catalog,
            pricing,
        }
    }
}

#[async_trait]
impl ProductRelationsReadPort for ProductRelationsReadRuntime {
    async fn list_relations(
        &self,
        context: PortContext,
        request: ListProductRelationsRequest,
    ) -> Result<Vec<ProductRelationDto>, PortError> {
        let budget = deadline(&context, PortCallPolicy::read())?;
        let tenant_id = tenant(&context)?;
        if request.product_id.is_nil() {
            return Err(PortError::validation(
                "product_relation.product_invalid",
                "Product relation target is invalid",
            ));
        }
        let service = ProductRelationService::new(self.db.clone());
        tokio::time::timeout(
            budget,
            ProductRelationsPort::list_relations(
                &service,
                tenant_id,
                request.product_id,
                request.relation_type,
            ),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "product_relation.read_timeout",
                "Product relations are temporarily unavailable",
            )
        })?
        .map_err(|error| relation_command_error(&error))
    }

    async fn read_recommendations(
        &self,
        context: PortContext,
        request: ProductRecommendationsRequest,
    ) -> Result<ProductRecommendationsProjection, PortError> {
        let budget = deadline(&context, PortCallPolicy::read())?.min(Duration::from_secs(2));
        let tenant_id = tenant(&context)?;
        let product_id = request.product_id;
        let catalog = self.catalog.clone().ok_or_else(|| {
            PortError::unavailable(
                "product_relation.catalog_unavailable",
                "Selected Product reader is unavailable",
            )
        })?;
        let end = tokio::time::Instant::now() + budget;
        let mut projection = if request.include_accessories {
            read_product_recommendations(
                self.db.clone(),
                catalog,
                context.clone().with_deadline(budget),
                request.product_id,
                request.fallback_locale,
            )
            .await?
        } else {
            crate::storefront::ProductRecommendations {
                related: read_related_products(
                    self.db.clone(),
                    catalog,
                    context.clone().with_deadline(budget),
                    request.product_id,
                    request.fallback_locale,
                )
                .await?,
                accessories: Vec::new(),
            }
        };
        if request.include_accessories
            && (!projection.related.is_empty() || !projection.accessories.is_empty())
            && let (Some(pricing), Some(scope)) = (&self.pricing, request.pricing)
            && context.channel.is_some()
            && !scope.channel_id.is_nil()
        {
            let remaining = end
                .saturating_duration_since(tokio::time::Instant::now())
                .min(Duration::from_millis(550));
            if !remaining.is_zero() {
                // Pricing enriches the already admitted cohort. Unavailable or
                // timed-out optional quotes must not suppress otherwise valid cards.
                let priced = tokio::time::timeout(
                    remaining,
                    attach_effective_recommendation_prices(
                        &mut projection,
                        pricing.as_ref(),
                        context.with_deadline(remaining),
                        scope.currency_code,
                        scope.channel_id,
                    ),
                )
                .await;
                if !matches!(priced, Ok(Ok(()))) {
                    for card in projection
                        .related
                        .iter_mut()
                        .chain(&mut projection.accessories)
                    {
                        card.price_from = None;
                    }
                }
            }
        }
        let card = |item: crate::storefront::RelatedProduct| RelatedProductCard {
            id: item.id,
            title: item.title,
            handle: item.handle,
            image: item.image,
            price_from: item.price_from,
        };
        Ok(ProductRecommendationsProjection {
            tenant_id,
            product_id,
            related: projection.related.into_iter().map(card).collect(),
            accessories: projection.accessories.into_iter().map(card).collect(),
        })
    }
}
