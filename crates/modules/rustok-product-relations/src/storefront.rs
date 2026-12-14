//! Bounded public recommendations from the merchant-managed Related group.
//! Relations owns candidate selection and order. Product alone decides what
//! the storefront may see for the current tenant, channel and locale.

use std::sync::Arc;
use std::time::Duration;

use rustok_api::{PortContext, PortError};
use rustok_product::{
    ProductCatalogReadPort, ProductStatus, StorefrontProductListImage,
    StorefrontProductProjectionRequest, StorefrontProductProjectionSubject,
    dto::ProductResponse,
};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::dto::RelationType;
use crate::entities::product_relation::{Column, Entity};

const MAX_CANDIDATES: u64 = 12;
const MAX_CARDS: usize = 8;
const MAX_PARALLEL: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct RelatedProduct {
    pub id: Uuid,
    pub title: String,
    pub handle: String,
    pub image: Option<StorefrontProductListImage>,
}

fn timeout_error() -> PortError {
    PortError::timeout("product_relations.read_timeout", "Related products are temporarily unavailable")
}

fn identity_matches(product: &ProductResponse, tenant_id: Uuid, id: Uuid) -> bool {
    product.id == id
        && product.tenant_id == tenant_id
        && product.status == ProductStatus::Active
        && product.published_at.is_some()
}

fn to_card(product: ProductResponse) -> Option<RelatedProduct> {
    // The Product owner already applied site locale admission and its copy fallback.
    let translation = product.translations.into_iter().next()?;
    if translation.title.trim().is_empty() || translation.handle.trim().is_empty() {
        return None;
    }
    let image = product.images.into_iter().min_by_key(|image| (image.position, image.id))
        .map(|image| StorefrontProductListImage {
            media_id: image.media_id,
            url: image.url,
            alt_text: image.alt_text,
            position: image.position,
        });
    Some(RelatedProduct { id: product.id, title: translation.title, handle: translation.handle, image })
}

async fn read_published(
    catalog: &dyn ProductCatalogReadPort,
    context: &PortContext,
    deadline: Instant,
    tenant_id: Uuid,
    product_id: Uuid,
    fallback_locale: &str,
) -> Result<Option<ProductResponse>, PortError> {
    let owner_context = context.clone().with_deadline(deadline.saturating_duration_since(Instant::now()));
    let result = catalog.read_storefront_product_projection(
        owner_context,
        StorefrontProductProjectionRequest {
            subject: StorefrontProductProjectionSubject::ProductId { product_id },
            locale: Some(context.locale.clone()),
            fallback_locale: Some(fallback_locale.to_owned()),
            public_channel_slug: context.channel.clone(),
        },
    ).await?;
    if result.as_ref().is_some_and(|p| !identity_matches(p, tenant_id, product_id)) {
        return Err(PortError::invariant_violation(
            "product_relations.public_projection_mismatch", "Related product scope was not confirmed",
        ));
    }
    Ok(result)
}

/// Requires a storefront-admitted caller. This never calls the administrative
/// Product projection or returns relation metadata, timestamps, or prices.
pub async fn read_related_products(
    db: DatabaseConnection,
    catalog: Arc<dyn ProductCatalogReadPort>,
    context: PortContext,
    product_id: Uuid,
    fallback_locale: String,
) -> Result<Vec<RelatedProduct>, PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id).ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| PortError::forbidden("product_relations.tenant_invalid", "Related products are unavailable"))?;
    if product_id.is_nil() {
        return Err(PortError::validation("product_relations.product_invalid", "Invalid product identifier"));
    }
    let budget = context.deadline_ms.map(Duration::from_millis).unwrap_or(TIMEOUT).min(TIMEOUT);
    let deadline = Instant::now() + budget;
    timeout_at(deadline, async {
        let candidates = Entity::find()
            .select_only()
            .column(Column::RelatedProductId)
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::ProductId.eq(product_id))
            .filter(Column::RelationType.eq(RelationType::Related.as_str()))
            .order_by_asc(Column::Position)
            .order_by_asc(Column::Id)
            .limit(MAX_CANDIDATES)
            .into_tuple::<Uuid>()
            .all(&db)
            .await
            .map_err(|_| PortError::unavailable(
                "product_relations.read_failed", "Related products are temporarily unavailable",
            ))?;
        if candidates.is_empty()
            || read_published(catalog.as_ref(), &context, deadline, tenant_id, product_id, &fallback_locale).await?.is_none()
        {
            return Ok(Vec::new());
        }

        let mut candidates = candidates.into_iter().enumerate();
        let mut reads = JoinSet::new();
        let mut results = Vec::new();
        loop {
            while reads.len() < MAX_PARALLEL {
                let Some((position, id)) = candidates.next() else { break; };
                if id == product_id || id.is_nil() {
                    continue;
                }
                let catalog = catalog.clone();
                let context = context.clone();
                let fallback_locale = fallback_locale.clone();
                reads.spawn(async move {
                    let product = read_published(
                        catalog.as_ref(), &context, deadline, tenant_id, id, &fallback_locale,
                    ).await?;
                    Ok::<_, PortError>((position, product.and_then(to_card)))
                });
            }
            let Some(result) = reads.join_next().await else { break; };
            let (position, card) = result.map_err(|_| PortError::unavailable(
                "product_relations.read_interrupted", "Related products are temporarily unavailable",
            ))??;
            if let Some(card) = card {
                results.push((position, card));
            }
        }
        results.sort_by_key(|(position, _)| *position);
        Ok(results.into_iter().take(MAX_CARDS).map(|(_, card)| card).collect())
    }).await.map_err(|_| timeout_error())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn projection(tenant_id: Uuid, product_id: Uuid) -> ProductResponse {
        serde_json::from_value(serde_json::json!({
            "id": product_id,
            "tenant_id": tenant_id,
            "status": "active",
            "fulfillment_requirement": "physical",
            "tags": [],
            "metadata": {"admin_note": "never public"},
            "created_at": "2026-12-14T00:00:00Z",
            "updated_at": "2026-12-14T00:00:00Z",
            "published_at": "2026-12-14T00:00:00Z",
            "revision": 1,
            "translations": [
                {"locale":"en", "title":"Trail shoe", "handle":"trail-shoe"}
            ],
            "variants": [],
            "images": [
                {"id":Uuid::from_u128(3),"media_id":Uuid::from_u128(4),"url":"/secondary","position":1},
                {"id":Uuid::from_u128(1),"media_id":Uuid::from_u128(2),"url":"/cover","position":0}
            ]
        })).expect("public Product snapshot")
    }

    #[test]
    fn rejects_owner_projection_outside_the_public_product_identity() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let mut product = projection(tenant, id);
        assert!(identity_matches(&product, tenant, id));
        assert!(!identity_matches(&product, Uuid::new_v4(), id));
        assert!(!identity_matches(&product, tenant, Uuid::new_v4()));
        product.published_at = None;
        assert!(!identity_matches(&product, tenant, id));
    }

    #[test]
    fn card_uses_owner_copy_and_gallery_cover() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let card = to_card(projection(tenant, id)).expect("complete public copy");
        assert_eq!(card.id, id);
        assert_eq!(card.title, "Trail shoe");
        assert_eq!(card.handle, "trail-shoe");
        assert_eq!(card.image.unwrap().url, "/cover");
    }
}
