//! Portable Price List identity and localized-copy lifecycle declarations.
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceListOwnerTranslationInput {
    pub locale: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreatePriceListOwnerInput {
    pub translations: Vec<PriceListOwnerTranslationInput>,
    pub list_type: String,
    pub status: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdatePriceListOwnerInput {
    pub translations: Option<Vec<PriceListOwnerTranslationInput>>,
    pub list_type: Option<String>,
    pub status: Option<String>,
    pub starts_at: Option<Option<DateTime<Utc>>>,
    pub ends_at: Option<Option<DateTime<Utc>>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceListOwnerSnapshot {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub list_type: String,
    pub status: String,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub rule_kind: Option<String>,
    pub adjustment_percent: Option<rust_decimal::Decimal>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub translations: Vec<PriceListOwnerTranslationInput>,
}

/// Storage and translation journal remain the Pricing owner's responsibility.
/// A write identity is required; this declaration does not promise durable command replay.
#[async_trait]
pub trait PriceListOwnerPort: Send + Sync {
    async fn create_price_list(
        &self,
        context: PortContext,
        input: CreatePriceListOwnerInput,
    ) -> Result<PriceListOwnerSnapshot, PortError>;

    async fn update_price_list(
        &self,
        context: PortContext,
        price_list_id: Uuid,
        input: UpdatePriceListOwnerInput,
    ) -> Result<PriceListOwnerSnapshot, PortError>;

    async fn delete_price_list(
        &self,
        context: PortContext,
        price_list_id: Uuid,
    ) -> Result<(), PortError>;
}
