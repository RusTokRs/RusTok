//! Public lifecycle, manual-create and recovery commands. The selected
//! Fulfillment owner owns the durable provider journal, original identities,
//! local transaction, stock participant and ambiguity/replay semantics.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    CancelFulfillmentInput, CreateFulfillmentInput, DeliverFulfillmentInput,
    FulfillmentReconciliationOperation, FulfillmentResponse, ReopenFulfillmentInput,
    ReshipFulfillmentInput, ShipFulfillmentInput,
};

/// Preserve a typed dependency/kernel cause and conservative invariant disposition. Logging
/// sites use a fixed diagnostic class rather than peer-controlled code/message text.
pub fn owner_port_error(error: &PortError) -> PortError {
    let mut cause = error.clone();
    if cause.kind == rustok_api::PortErrorKind::InvariantViolation {
        cause.retryable = false;
    }
    cause
}

/// Stable identifier of the built-in manual fulfillment provider.
pub const MANUAL_FULFILLMENT_PROVIDER_ID: &str = "manual";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
pub struct FulfillmentProviderOperationResult {
    pub provider_id: String,
    pub external_reference: Option<String>,
    pub tracking_number: Option<String>,
    pub metadata: Value,
}

#[async_trait]
pub trait FulfillmentAdminCommandPort: Send + Sync {
    async fn ship_fulfillment(
        &self,
        context: PortContext,
        request: ShipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    async fn deliver_fulfillment(
        &self,
        context: PortContext,
        request: DeliverAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    async fn reopen_fulfillment(
        &self,
        context: PortContext,
        request: ReopenAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    async fn reship_fulfillment(
        &self,
        context: PortContext,
        request: ReshipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    async fn cancel_fulfillment(
        &self,
        context: PortContext,
        request: CancelAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    /// Optional selected capability, never emulated by a full cancellation or a native fallback.
    async fn cancel_pending_fulfillment(
        &self,
        _context: PortContext,
        _request: CancelAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(PortError::unavailable(
            "fulfillment.pending_cancellation_not_configured",
            "selected Fulfillment owner does not support conditional pending cancellation",
        )
        .with_retryable(false))
    }

    /// Recovery stays with the owner of the durable journal/progress, not the composing caller.
    async fn retry_local_persistence(
        &self,
        _context: PortContext,
        _request: RetryLocalFulfillmentPersistenceRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(PortError::unavailable(
            "fulfillment.local_recovery_not_configured",
            "selected Fulfillment owner does not support local provider-result recovery",
        )
        .with_retryable(false))
    }

    /// Record an explicit operator decision for an unresolved owner journal entry.
    /// This is a state-conditional write, not a carrier retry or a deduplicated receipt.
    async fn resolve_provider_operation(
        &self,
        _context: PortContext,
        _request: ResolveFulfillmentProviderOperationRequest,
    ) -> Result<FulfillmentReconciliationOperation, PortError> {
        Err(PortError::unavailable(
            "fulfillment.provider_resolution_unavailable",
            "selected Fulfillment owner does not support provider operation resolution",
        ))
    }

    /// Quarantine a bounded batch of stale executing operations for the context tenant.
    /// Do not retry the carrier or assume an unknown operation had no effect.
    async fn quarantine_stale_provider_operations(
        &self,
        _context: PortContext,
        _request: QuarantineStaleFulfillmentOperationsRequest,
    ) -> Result<u64, PortError> {
        Err(PortError::unavailable(
            "fulfillment.provider_quarantine_unavailable",
            "selected Fulfillment owner does not support provider operation quarantine",
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShipAdminFulfillmentRequest {
    pub fulfillment_id: Uuid,
    pub input: ShipFulfillmentInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliverAdminFulfillmentRequest {
    pub fulfillment_id: Uuid,
    pub input: DeliverFulfillmentInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReopenAdminFulfillmentRequest {
    pub fulfillment_id: Uuid,
    pub input: ReopenFulfillmentInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReshipAdminFulfillmentRequest {
    pub fulfillment_id: Uuid,
    pub input: ReshipFulfillmentInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelAdminFulfillmentRequest {
    pub fulfillment_id: Uuid,
    pub input: CancelFulfillmentInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryLocalFulfillmentPersistenceRequest {
    pub operation_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveFulfillmentProviderOperationRequest {
    pub operation_id: Uuid,
    pub resolution: FulfillmentProviderResolution,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FulfillmentProviderResolution {
    Failed {
        reason: String,
    },
    Succeeded {
        provider_result: FulfillmentProviderOperationResult,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct QuarantineStaleFulfillmentOperationsRequest {
    pub stale_after_seconds: u64,
    pub limit: u64,
}

impl QuarantineStaleFulfillmentOperationsRequest {
    pub fn new(stale_after_seconds: u64, limit: u64) -> Self {
        Self {
            stale_after_seconds: stale_after_seconds.clamp(60, 7 * 24 * 60 * 60),
            limit: limit.clamp(1, 500),
        }
    }
}

#[async_trait]
pub trait FulfillmentAdminCreateCommandPort: Send + Sync {
    async fn create_fulfillment(
        &self,
        context: PortContext,
        request: CreateAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError>;

    /// Resume one existing label operation; its owner journal supplies the original key.
    async fn retry_create_label(
        &self,
        context: PortContext,
        _request: RetryCreateLabelRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        context.require_read_semantics()?;
        Err(PortError::unavailable(
            "fulfillment.create_label_recovery_unavailable",
            "Fulfillment label recovery is not available",
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAdminFulfillmentRequest {
    pub input: CreateFulfillmentInput,
    pub provider_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryCreateLabelRequest {
    pub operation_id: Uuid,
}

/// Explicitly absent lifecycle writer; does not attempt carrier or local storage.
struct WithheldLifecycleCommands;
fn withheld_lifecycle() -> PortError {
    PortError::unavailable(
        "fulfillment.admin_command_unavailable",
        "Fulfillment lifecycle command owner is unavailable",
    )
}
#[async_trait]
impl FulfillmentAdminCommandPort for WithheldLifecycleCommands {
    async fn ship_fulfillment(
        &self,
        _: PortContext,
        _: ShipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(withheld_lifecycle())
    }
    async fn deliver_fulfillment(
        &self,
        _: PortContext,
        _: DeliverAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(withheld_lifecycle())
    }
    async fn reopen_fulfillment(
        &self,
        _: PortContext,
        _: ReopenAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(withheld_lifecycle())
    }
    async fn reship_fulfillment(
        &self,
        _: PortContext,
        _: ReshipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(withheld_lifecycle())
    }
    async fn cancel_fulfillment(
        &self,
        _: PortContext,
        _: CancelAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(withheld_lifecycle())
    }
}

struct WithheldCreateCommands;
#[async_trait]
impl FulfillmentAdminCreateCommandPort for WithheldCreateCommands {
    async fn create_fulfillment(
        &self,
        _: PortContext,
        _: CreateAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        Err(PortError::unavailable(
            "fulfillment.admin_create_command_unavailable",
            "Fulfillment create command owner is unavailable",
        ))
    }
}

/// Selected public lifecycle command carrier. The host chooses its owner.
#[derive(Clone)]
pub struct FulfillmentAdminCommandRuntime {
    command_port: Arc<dyn FulfillmentAdminCommandPort>,
}
impl FulfillmentAdminCommandRuntime {
    pub fn new(command_port: Arc<dyn FulfillmentAdminCommandPort>) -> Self {
        Self { command_port }
    }
    pub fn unavailable() -> Self {
        Self::new(Arc::new(WithheldLifecycleCommands))
    }
    pub fn command_port(&self) -> Arc<dyn FulfillmentAdminCommandPort> {
        self.command_port.clone()
    }
}

/// Selected public manual-create/label-recovery carrier, independent of lifecycle.
#[derive(Clone)]
pub struct FulfillmentAdminCreateCommandRuntime {
    command_port: Arc<dyn FulfillmentAdminCreateCommandPort>,
}
impl FulfillmentAdminCreateCommandRuntime {
    pub fn new(command_port: Arc<dyn FulfillmentAdminCreateCommandPort>) -> Self {
        Self { command_port }
    }
    pub fn unavailable() -> Self {
        Self::new(Arc::new(WithheldCreateCommands))
    }
    pub fn command_port(&self) -> Arc<dyn FulfillmentAdminCreateCommandPort> {
        self.command_port.clone()
    }
}

#[derive(Clone, Default)]
pub struct FulfillmentAdminCommandBinding {
    writer: Option<Arc<dyn FulfillmentAdminCommandPort>>,
}
impl FulfillmentAdminCommandBinding {
    pub fn register(
        &mut self,
        writer: Arc<dyn FulfillmentAdminCommandPort>,
    ) -> Result<(), PortError> {
        if self.writer.is_some() {
            return Err(PortError::conflict(
                "fulfillment.lifecycle_writer_already_registered",
                "Fulfillment lifecycle writer is already registered",
            ));
        }
        self.writer = Some(writer);
        Ok(())
    }
    pub fn writer(&self) -> Option<Arc<dyn FulfillmentAdminCommandPort>> {
        self.writer.clone()
    }
}

#[derive(Clone, Default)]
pub struct FulfillmentAdminCreateCommandBinding {
    writer: Option<Arc<dyn FulfillmentAdminCreateCommandPort>>,
}
impl FulfillmentAdminCreateCommandBinding {
    pub fn register(
        &mut self,
        writer: Arc<dyn FulfillmentAdminCreateCommandPort>,
    ) -> Result<(), PortError> {
        if self.writer.is_some() {
            return Err(PortError::conflict(
                "fulfillment.create_writer_already_registered",
                "Fulfillment create writer is already registered",
            ));
        }
        self.writer = Some(writer);
        Ok(())
    }
    pub fn writer(&self) -> Option<Arc<dyn FulfillmentAdminCreateCommandPort>> {
        self.writer.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortActor, PortErrorKind};
    use std::{
        task::{Context, Poll, Waker},
        time::Duration,
    };

    #[test]
    fn absent_commands_and_duplicate_writers_fail_closed() {
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::service("fixture"),
            "en",
            "fixture",
        )
        .with_deadline(Duration::from_secs(2))
        .with_idempotency_key("original-key");
        let lifecycle = FulfillmentAdminCommandRuntime::unavailable().command_port();
        let create = FulfillmentAdminCreateCommandRuntime::unavailable().command_port();
        let mut lifecycle_binding = FulfillmentAdminCommandBinding::default();
        lifecycle_binding.register(lifecycle.clone()).unwrap();
        assert_eq!(
            lifecycle_binding
                .register(lifecycle.clone())
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict
        );
        let mut create_binding = FulfillmentAdminCreateCommandBinding::default();
        create_binding.register(create.clone()).unwrap();
        assert_eq!(
            create_binding.register(create.clone()).unwrap_err().kind,
            PortErrorKind::Conflict
        );
        let mut task = Context::from_waker(Waker::noop());
        let mut cancel = lifecycle.cancel_fulfillment(
            context.clone(),
            CancelAdminFulfillmentRequest {
                fulfillment_id: Uuid::new_v4(),
                input: CancelFulfillmentInput {
                    reason: None,
                    metadata: serde_json::json!({}),
                },
            },
        );
        assert!(
            matches!(cancel.as_mut().poll(&mut task), Poll::Ready(Err(error)) if error.kind == PortErrorKind::Unavailable)
        );
        let mut retry = create.retry_create_label(
            context,
            RetryCreateLabelRequest {
                operation_id: Uuid::new_v4(),
            },
        );
        assert!(
            matches!(retry.as_mut().poll(&mut task), Poll::Ready(Err(error)) if error.kind == PortErrorKind::Unavailable)
        );
    }
}
