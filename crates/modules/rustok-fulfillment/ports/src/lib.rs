//! Fulfillment-owned shipping option and shipment contracts.

mod lifecycle_read;
mod lifecycle_status;
mod shipping_option_commands;

pub use lifecycle_read::{
    FindLatestFulfillmentByOrderProjectionRequest, FulfillmentItemResponse,
    FulfillmentLifecycleReadBinding, FulfillmentProjectionPage, FulfillmentReadPort,
    FulfillmentReconciliationOperation, FulfillmentResponse, ListFulfillmentProjectionsRequest,
    ListFulfillmentReconciliationRequest, ReadFulfillmentProjectionRequest,
};

pub use lifecycle_status::FulfillmentStatusKind;
pub use shipping_option_commands::{
    CreateAdminShippingOptionRequest, CreateShippingOptionInput,
    DeactivateAdminShippingOptionRequest, ReactivateAdminShippingOptionRequest,
    ShippingOptionAdminCommandBinding, ShippingOptionAdminCommandPort,
    ShippingOptionTranslationInput, UpdateAdminShippingOptionRequest, UpdateShippingOptionInput,
};

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

/// Transport-neutral owner boundary for storefront-complete shipping-option reads.
#[async_trait]
pub trait ShippingOptionReadPort: Send + Sync {
    async fn list_shipping_option_projections(
        &self,
        context: PortContext,
        request: ListShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError>;

    async fn read_shipping_option_projection(
        &self,
        context: PortContext,
        request: ReadShippingOptionProjectionRequest,
    ) -> Result<ShippingOptionResponse, PortError>;
}

/// Transport-neutral owner boundary for administrative shipping-option reads.
#[async_trait]
pub trait ShippingOptionAdminReadPort: Send + Sync {
    async fn list_all_shipping_option_projections(
        &self,
        context: PortContext,
        request: ListAllShippingOptionProjectionsRequest,
    ) -> Result<Vec<ShippingOptionResponse>, PortError>;
}

/// Module runtime binding for the two views of one shipping option catalog.
/// The host selects both readers together, without filling in half the catalog
/// from a different provider.
#[derive(Clone)]
pub struct ShippingOptionReadBinding {
    pub storefront: Arc<dyn ShippingOptionReadPort>,
    pub admin: Arc<dyn ShippingOptionAdminReadPort>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ListShippingOptionProjectionsRequest {
    pub requested_locale: Option<String>,
    pub tenant_default_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ListAllShippingOptionProjectionsRequest {
    pub requested_locale: Option<String>,
    pub tenant_default_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadShippingOptionProjectionRequest {
    pub shipping_option_id: Uuid,
    pub requested_locale: Option<String>,
    pub tenant_default_locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ShippingOptionResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub currency_code: String,
    pub amount: Decimal,
    pub provider_id: String,
    pub active: bool,
    pub allowed_shipping_profile_slugs: Option<Vec<String>>,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub requested_locale: Option<String>,
    pub effective_locale: Option<String>,
    pub available_locales: Vec<String>,
    pub translation_revision: String,
    pub translations: Vec<ShippingOptionTranslationResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ShippingOptionTranslationResponse {
    pub locale: String,
    pub name: String,
}
