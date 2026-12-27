use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

/// Maximum number of item projections in one complete shipment.
pub const MAX_SHIPMENT_STOCK_ITEMS: usize = 1024;

/// Transport-neutral Fulfillment owner boundary for shipment lifecycle reads.
///
/// An admitted adapter must enforce the tenant and caller authority in context,
/// honor the read deadline, and return only projections within the requested scope.
/// A failed read must return a typed error, not fall back to another owner.
#[async_trait]
pub trait FulfillmentReadPort: Send + Sync {
    async fn read_fulfillment_projection(
        &self,
        context: PortContext,
        request: ReadFulfillmentProjectionRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    /// Return complete child projections (at most MAX_SHIPMENT_STOCK_ITEMS), never truncated
    /// items. Native pagination accepts 1..=100 parents per page with a stable created-at/ID
    /// order. Selected readers must honor that bounded page size, not silently shorten pages.
    /// Totals are owner read facts, not a snapshot lease across requests; consumers may refuse
    /// changing totals, incomplete pages or repeated identities before any effect.
    async fn list_fulfillment_projections(
        &self,
        context: PortContext,
        request: ListFulfillmentProjectionsRequest,
    ) -> Result<FulfillmentProjectionPage, PortError>;

    async fn find_latest_fulfillment_by_order_projection(
        &self,
        context: PortContext,
        request: FindLatestFulfillmentByOrderProjectionRequest,
    ) -> Result<Option<FulfillmentResponse>, PortError>;

    /// Oldest unresolved provider operations for the context tenant, without journal payloads.
    async fn list_reconciliation_operations(
        &self,
        context: PortContext,
        _request: ListFulfillmentReconciliationRequest,
    ) -> Result<Vec<FulfillmentReconciliationOperation>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        Err(PortError::unavailable(
            "fulfillment.reconciliation_read_unavailable",
            "selected Fulfillment owner does not expose the recovery queue",
        ))
    }
}

/// Selected shipment reader for all Commerce consumers. Separate from shipping options.
#[derive(Clone, Default)]
pub struct FulfillmentLifecycleReadBinding {
    reader: Option<Arc<dyn FulfillmentReadPort>>,
}

impl FulfillmentLifecycleReadBinding {
    /// Exactly one module may fill the host's selected shipment read slot.
    pub fn register(&mut self, reader: Arc<dyn FulfillmentReadPort>) -> Result<(), PortError> {
        if self.reader.is_some() {
            return Err(PortError::conflict(
                "fulfillment.lifecycle_reader_already_registered",
                "The Fulfillment shipment read slot already has a reader",
            ));
        }
        self.reader = Some(reader);
        Ok(())
    }

    pub fn reader(&self) -> Option<Arc<dyn FulfillmentReadPort>> {
        self.reader.clone()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadFulfillmentProjectionRequest {
    pub fulfillment_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListFulfillmentProjectionsRequest {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
    pub order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulfillmentProjectionPage {
    pub items: Vec<FulfillmentResponse>,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FindLatestFulfillmentByOrderProjectionRequest {
    pub order_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListFulfillmentReconciliationRequest {
    pub limit: u64,
}

impl ListFulfillmentReconciliationRequest {
    pub fn new(limit: u64) -> Self {
        Self {
            limit: limit.clamp(1, 500),
        }
    }
}

/// Admin list projection. Provider request/result, raw errors and replay keys are private.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulfillmentReconciliationOperation {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub fulfillment_id: Uuid,
    pub operation: String,
    pub provider_id: String,
    pub status: String,
    pub provider_reference: Option<String>,
    pub provider_result_present: bool,
    pub error_present: bool,
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    pub updated_at: chrono::DateTime<chrono::FixedOffset>,
    pub provider_completed_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    pub committed_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FulfillmentResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub shipping_option_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub status: String,
    pub carrier: Option<String>,
    pub tracking_number: Option<String>,
    pub delivered_note: Option<String>,
    pub cancellation_reason: Option<String>,
    pub items: Vec<FulfillmentItemResponse>,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub shipped_at: Option<DateTime<Utc>>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub cancelled_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FulfillmentItemResponse {
    pub id: Uuid,
    pub fulfillment_id: Uuid,
    pub order_line_item_id: Uuid,
    pub quantity: i32,
    pub shipped_quantity: i32,
    pub delivered_quantity: i32,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
