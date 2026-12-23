//! Published Product Relations operations; no persistence or owner runtime.
pub mod dto;
mod key;
pub use dto::*;
pub use key::*;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_product_ports::{StorefrontProductListImage, StorefrontProductListPrice};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListProductRelationsRequest {
    pub product_id: Uuid,
    pub relation_type: Option<RelationType>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecommendationPriceScope {
    pub currency_code: String,
    pub channel_id: Uuid,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProductRecommendationsRequest {
    pub product_id: Uuid,
    pub fallback_locale: String,
    pub include_accessories: bool,
    /// Only supplied when the caller has admitted the optional Pricing capability.
    pub pricing: Option<RecommendationPriceScope>,
}

/// Public card contains no private eligible SKU cohort used for quote verification.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelatedProductCard {
    pub id: Uuid,
    pub title: String,
    pub handle: String,
    pub image: Option<StorefrontProductListImage>,
    pub price_from: Option<StorefrontProductListPrice>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProductRecommendationsProjection {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub related: Vec<RelatedProductCard>,
    pub accessories: Vec<RelatedProductCard>,
}

#[async_trait]
pub trait ProductRelationsReadPort: Send + Sync {
    async fn list_relations(
        &self,
        context: PortContext,
        request: ListProductRelationsRequest,
    ) -> Result<Vec<ProductRelationDto>, PortError>;

    /// The owner selects relation candidates, verifies Product visibility and
    /// optionally hydrates prices through its selected Pricing owner.
    async fn read_recommendations(
        &self,
        context: PortContext,
        request: ProductRecommendationsRequest,
    ) -> Result<ProductRecommendationsProjection, PortError>;
}

/// Receipt-bound owner operations. Repeated keys return the original committed response.
#[async_trait]
pub trait ProductRelationsWritePort: Send + Sync {
    async fn create_relation(
        &self,
        context: PortContext,
        input: CreateProductRelationInput,
    ) -> Result<ProductRelationDto, PortError>;
    async fn update_relation(
        &self,
        context: PortContext,
        relation_id: Uuid,
        input: UpdateProductRelationInput,
    ) -> Result<ProductRelationDto, PortError>;
    async fn delete_relation(
        &self,
        context: PortContext,
        relation_id: Uuid,
    ) -> Result<(), PortError>;
    async fn reorder_relations(
        &self,
        context: PortContext,
        input: ReorderProductRelationsInput,
    ) -> Result<Vec<ProductRelationDto>, PortError>;
}
