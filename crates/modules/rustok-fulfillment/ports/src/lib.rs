//! Fulfillment-owned shipping option and shipment contracts.

mod admin_commands;
mod checkout_execution;
mod command_inputs;
mod lifecycle_read;
mod lifecycle_status;
mod paid_label_recovery;
mod shipment_stock;
mod shipping_option_commands;

pub use admin_commands::{
    CancelAdminFulfillmentRequest, CreateAdminFulfillmentRequest, DeliverAdminFulfillmentRequest,
    FulfillmentAdminCommandBinding, FulfillmentAdminCommandPort, FulfillmentAdminCommandRuntime,
    FulfillmentAdminCreateCommandBinding, FulfillmentAdminCreateCommandPort,
    FulfillmentAdminCreateCommandRuntime, FulfillmentProviderOperationResult,
    FulfillmentProviderResolution, MANUAL_FULFILLMENT_PROVIDER_ID,
    QuarantineStaleFulfillmentOperationsRequest, ReopenAdminFulfillmentRequest,
    ReshipAdminFulfillmentRequest, ResolveFulfillmentProviderOperationRequest,
    RetryCreateLabelRequest, RetryLocalFulfillmentPersistenceRequest, ShipAdminFulfillmentRequest,
    owner_port_error,
};
pub use checkout_execution::{
    CHECKOUT_FULFILLMENT_MANUAL_RECONCILIATION_CODE, CheckoutFulfillmentCommand,
    CheckoutFulfillmentExecutionBinding, CheckoutFulfillmentExecutionPort,
    CheckoutFulfillmentItemCommand, EnsureCheckoutFulfillmentsRequest,
    ReadCheckoutFulfillmentsRequest, validate_checkout_fulfillment_response,
};
pub use command_inputs::{
    CancelFulfillmentInput, CreateFulfillmentInput, CreateFulfillmentItemInput,
    DeliverFulfillmentInput, FulfillmentItemQuantityInput, ReopenFulfillmentInput,
    ReshipFulfillmentInput, ShipFulfillmentInput,
};

pub use lifecycle_read::{
    FindLatestFulfillmentByOrderProjectionRequest, FulfillmentItemResponse,
    FulfillmentLifecycleReadBinding, FulfillmentProjectionPage, FulfillmentReadPort,
    FulfillmentReconciliationOperation, FulfillmentResponse, ListFulfillmentProjectionsRequest,
    ListFulfillmentReconciliationRequest, MAX_SHIPMENT_STOCK_ITEMS,
    ReadFulfillmentProjectionRequest, read_complete_order_shipment_history,
};

pub use lifecycle_status::FulfillmentStatusKind;
pub use paid_label_recovery::{
    PAID_LABEL_RECOVERY_ACTOR, PAID_LABEL_SWEEP_PAGE_LIMIT, PaidOrderLabelRecoveryBinding,
    PaidOrderLabelRecoveryPort, PaidOrderLabelSweepRequest, PendingCreateLabelOperation,
    PendingCreateLabelOperationsPage, PendingCreateLabelSweepEntry, validate_paid_label_operation,
    validate_paid_label_sweep_page, validate_paid_order_label_queue,
};
pub use shipment_stock::{
    NoopShipmentStockPort, PreparedShipmentStock, ShipmentStockAction, ShipmentStockError,
    ShipmentStockItemScope, ShipmentStockPort, ShipmentStockRequest, ShipmentStockScope,
    UnconfiguredShipmentStockPort,
};
pub use shipping_option_commands::{
    CreateAdminShippingOptionRequest, CreateShippingOptionInput,
    DeactivateAdminShippingOptionRequest, ReactivateAdminShippingOptionRequest,
    ShippingOptionAdminCommandBinding, ShippingOptionAdminCommandPort,
    ShippingOptionAdminCommandRuntime, ShippingOptionTranslationInput,
    UpdateAdminShippingOptionRequest, UpdateShippingOptionInput,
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
