use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    CancelFulfillmentInput, DeliverFulfillmentInput, FulfillmentResponse, ReopenFulfillmentInput,
    ReshipFulfillmentInput, ShipFulfillmentInput,
};
use crate::entities::provider_operation;
use crate::error::{FulfillmentError, map_fulfillment_error_without_context};
use crate::providers::{
    FulfillmentProviderOperationRequest, FulfillmentProviderOperationResult,
    FulfillmentProviderRegistry, MANUAL_FULFILLMENT_PROVIDER_ID, validate_provider_metadata_safety,
};
use crate::services::{
    BeginProviderOperation, FulfillmentProviderOperationJournal, FulfillmentService,
    PROVIDER_OPERATION_COMMITTED, PROVIDER_OPERATION_EXECUTING,
    PROVIDER_OPERATION_RECONCILIATION_REQUIRED, PROVIDER_OPERATION_SUCCEEDED,
};
use crate::shipment_stock::{PreparedFulfillmentStock, ShipmentStockAction, ShipmentStockPort};

mod recovery;

const ADMIN_COMMAND_BOUNDARY: &str = "fulfillment_admin_command_port";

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
    ) -> Result<crate::FulfillmentReconciliationOperation, PortError> {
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

pub struct InProcessFulfillmentAdminCommandPort {
    service: FulfillmentService,
    operation_journal: FulfillmentProviderOperationJournal,
    provider_registry: FulfillmentProviderRegistry,
}

impl InProcessFulfillmentAdminCommandPort {
    pub fn new(db: DatabaseConnection, provider_registry: FulfillmentProviderRegistry) -> Self {
        Self {
            service: FulfillmentService::new(db.clone()),
            operation_journal: FulfillmentProviderOperationJournal::new(db),
            provider_registry,
        }
    }

    /// Wires the stock owner used by ship / cancel / reopen. Without it those commands fail.
    #[must_use]
    pub fn with_shipment_stock_port(self, port: Arc<dyn ShipmentStockPort>) -> Self {
        let service = self.service.with_shipment_stock_port(port);
        Self { service, ..self }
    }
}

pub fn in_process_fulfillment_admin_command_port(
    db: DatabaseConnection,
    provider_registry: FulfillmentProviderRegistry,
) -> Arc<dyn FulfillmentAdminCommandPort> {
    Arc::new(InProcessFulfillmentAdminCommandPort::new(
        db,
        provider_registry,
    ))
}

#[derive(Clone)]
pub struct FulfillmentAdminCommandRuntime {
    command_port: Arc<dyn FulfillmentAdminCommandPort>,
}

impl FulfillmentAdminCommandRuntime {
    pub fn new(command_port: Arc<dyn FulfillmentAdminCommandPort>) -> Self {
        Self { command_port }
    }

    pub fn in_process(
        db: DatabaseConnection,
        provider_registry: FulfillmentProviderRegistry,
    ) -> Self {
        Self::new(in_process_fulfillment_admin_command_port(
            db,
            provider_registry,
        ))
    }

    /// In-process runtime whose lifecycle commands move stock through `shipment_stock`.
    pub fn in_process_with_shipment_stock(
        db: DatabaseConnection,
        provider_registry: FulfillmentProviderRegistry,
        shipment_stock: Arc<dyn ShipmentStockPort>,
    ) -> Self {
        Self::new(Arc::new(
            InProcessFulfillmentAdminCommandPort::new(db, provider_registry)
                .with_shipment_stock_port(shipment_stock),
        ))
    }

    pub fn command_port(&self) -> Arc<dyn FulfillmentAdminCommandPort> {
        self.command_port.clone()
    }
}

#[async_trait]
impl FulfillmentAdminCommandPort for InProcessFulfillmentAdminCommandPort {
    async fn ship_fulfillment(
        &self,
        context: PortContext,
        request: ShipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        const OPERATION: &str = "ship_admin_fulfillment";
        let started = std::time::Instant::now();
        require_write_admission(&context, OPERATION)?;
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        if request.fulfillment_id.is_nil() {
            let error =
                PortError::validation("fulfillment.validation", "fulfillment_id must not be nil");
            log_port_error(&context, OPERATION, "fulfillment_id", &error);
            return Err(error);
        }
        tracing::debug!(
            owner = "rustok_fulfillment",
            operation = OPERATION,
            correlation_id = %context.correlation_id,
            fulfillment_id = %request.fulfillment_id,
            boundary = ADMIN_COMMAND_BOUNDARY,
            "executing ship fulfillment command"
        );
        request.input.validate().map_err(|_| {
            PortError::validation(
                "fulfillment.validation",
                "fulfillment shipment request is invalid",
            )
        })?;

        let current = self
            .service
            .get_fulfillment(tenant_id, request.fulfillment_id)
            .await
            .map_err(|error| map_fulfillment_error(&context, OPERATION, error))?;
        let provider_id = self
            .provider_id_for_fulfillment(&context, OPERATION, tenant_id, &current)
            .await?;
        let ShipFulfillmentInput {
            carrier,
            tracking_number,
            items,
            metadata,
        } = request.input;
        let provider_request = operation_request(
            &context,
            tenant_id,
            request.fulfillment_id,
            merge_metadata(
                metadata.clone(),
                serde_json::json!({
                    "commerce_orchestration": {
                        "operation": "ship",
                        "carrier": carrier,
                        "tracking_number": tracking_number,
                        "items": items
                    }
                }),
            )?,
        )?;
        let execution_context = crate::shipment_stock::remaining_stock_context(&context, started)?;
        let journaled = self
            .execute_provider_operation(
                &execution_context,
                OPERATION,
                provider_id.as_str(),
                "ship",
                provider_request,
                Some((ShipmentStockAction::Ship, items.clone())),
                None,
            )
            .await?;
        if journaled.committed {
            // The initial projection may predate a concurrent owner commit. Journal replay
            // acknowledges retained effects, not that earlier potentially Pending snapshot.
            crate::shipment_stock::remaining_stock_context(&context, started)?;
            return self
                .service
                .get_fulfillment(tenant_id, request.fulfillment_id)
                .await
                .map_err(|error| map_fulfillment_error(&context, OPERATION, error));
        }

        let input = ShipFulfillmentInput {
            carrier,
            tracking_number: journaled
                .result
                .tracking_number
                .clone()
                .unwrap_or(tracking_number),
            items,
            metadata,
        };
        let updated = match journaled.prepared_stock {
            Some(prepared) => {
                self.service
                    .ship_fulfillment_with_prepared_provider_result(
                        prepared,
                        input,
                        journaled.result.metadata.clone(),
                        journaled.operation_id,
                    )
                    .await
            }
            None => {
                self.service
                    .ship_fulfillment_with_provider_result(
                        crate::shipment_stock::remaining_stock_context(&context, started)?,
                        request.fulfillment_id,
                        input,
                        journaled.result.metadata.clone(),
                        journaled.operation_id,
                    )
                    .await
            }
        };
        match updated {
            Ok(updated) => {
                self.ensure_committed(
                    &context,
                    tenant_id,
                    OPERATION,
                    journaled.operation_id,
                    "ship",
                )
                .await?;
                Ok(updated)
            }
            Err(error) => {
                self.mark_local_persistence_reconciliation(
                    &context,
                    tenant_id,
                    OPERATION,
                    journaled.operation_id,
                    "ship",
                )
                .await;
                if matches!(&error, FulfillmentError::OwnerPort(_)) {
                    Err(map_fulfillment_error(&context, OPERATION, error).with_retryable(false))
                } else {
                    Err(reconciliation_error(&context, OPERATION, "ship", &error))
                }
            }
        }
    }

    async fn deliver_fulfillment(
        &self,
        context: PortContext,
        request: DeliverAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        const OPERATION: &str = "deliver_admin_fulfillment";
        require_write_admission(&context, OPERATION)?;
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        if request.fulfillment_id.is_nil() {
            let error =
                PortError::validation("fulfillment.validation", "fulfillment_id must not be nil");
            log_port_error(&context, OPERATION, "fulfillment_id", &error);
            return Err(error);
        }
        tracing::debug!(
            owner = "rustok_fulfillment",
            operation = OPERATION,
            correlation_id = %context.correlation_id,
            fulfillment_id = %request.fulfillment_id,
            boundary = ADMIN_COMMAND_BOUNDARY,
            "executing deliver fulfillment command"
        );
        request.input.validate().map_err(|_| {
            PortError::validation(
                "fulfillment.validation",
                "fulfillment delivery request is invalid",
            )
        })?;
        self.execute_progress_command(&context, tenant_id, ProgressCommand::Deliver(request))
            .await
    }

    async fn reopen_fulfillment(
        &self,
        context: PortContext,
        request: ReopenAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        const OPERATION: &str = "reopen_admin_fulfillment";
        require_write_admission(&context, OPERATION)?;
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        if request.fulfillment_id.is_nil() {
            let error =
                PortError::validation("fulfillment.validation", "fulfillment_id must not be nil");
            log_port_error(&context, OPERATION, "fulfillment_id", &error);
            return Err(error);
        }
        tracing::debug!(
            owner = "rustok_fulfillment",
            operation = OPERATION,
            correlation_id = %context.correlation_id,
            fulfillment_id = %request.fulfillment_id,
            boundary = ADMIN_COMMAND_BOUNDARY,
            "executing reopen fulfillment command"
        );
        self.execute_progress_command(&context, tenant_id, ProgressCommand::Reopen(request))
            .await
    }

    async fn reship_fulfillment(
        &self,
        context: PortContext,
        request: ReshipAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        const OPERATION: &str = "reship_admin_fulfillment";
        let started = std::time::Instant::now();
        require_write_admission(&context, OPERATION)?;
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        if request.fulfillment_id.is_nil() {
            let error =
                PortError::validation("fulfillment.validation", "fulfillment_id must not be nil");
            log_port_error(&context, OPERATION, "fulfillment_id", &error);
            return Err(error);
        }
        tracing::debug!(
            owner = "rustok_fulfillment",
            operation = OPERATION,
            correlation_id = %context.correlation_id,
            fulfillment_id = %request.fulfillment_id,
            boundary = ADMIN_COMMAND_BOUNDARY,
            "executing reship fulfillment command"
        );
        request.input.validate().map_err(|_| {
            PortError::validation(
                "fulfillment.validation",
                "fulfillment reship request is invalid",
            )
        })?;

        let current = self
            .service
            .get_fulfillment(tenant_id, request.fulfillment_id)
            .await
            .map_err(|error| map_fulfillment_error(&context, OPERATION, error))?;
        let provider_id = self
            .provider_id_for_fulfillment(&context, OPERATION, tenant_id, &current)
            .await?;
        let ReshipFulfillmentInput {
            carrier,
            tracking_number,
            items,
            metadata,
        } = request.input;
        let provider_request = operation_request(
            &context,
            tenant_id,
            request.fulfillment_id,
            merge_metadata(
                metadata.clone(),
                serde_json::json!({
                    "commerce_orchestration": {
                        "operation": "reship",
                        "carrier": carrier,
                        "tracking_number": tracking_number,
                        "items": items
                    }
                }),
            )?,
        )?;
        let execution_context = crate::shipment_stock::remaining_stock_context(&context, started)?;
        let journaled = self
            .execute_provider_operation(
                &execution_context,
                OPERATION,
                provider_id.as_str(),
                "reship",
                provider_request,
                Some((ShipmentStockAction::Reconsume, None)),
                Some("delivered"),
            )
            .await?;
        if journaled.committed {
            // The initial projection may predate a concurrent owner commit. Journal replay
            // acknowledges retained effects, not that earlier potentially Pending snapshot.
            crate::shipment_stock::remaining_stock_context(&context, started)?;
            return self
                .service
                .get_fulfillment(tenant_id, request.fulfillment_id)
                .await
                .map_err(|error| map_fulfillment_error(&context, OPERATION, error));
        }

        let updated = async {
            let apply_context = match journaled.prepared_stock.as_ref() {
                Some(prepared) => prepared.remaining_context(),
                None => crate::shipment_stock::remaining_stock_context(&context, started),
            }
            .map_err(FulfillmentError::OwnerPort)?;
            self.service
                .reship_fulfillment_with_prepared_provider_result(
                    apply_context,
                    journaled.prepared_stock,
                    request.fulfillment_id,
                    ReshipFulfillmentInput {
                        carrier,
                        tracking_number: journaled
                            .result
                            .tracking_number
                            .clone()
                            .unwrap_or(tracking_number),
                        items,
                        metadata,
                    },
                    journaled.result.metadata.clone(),
                    journaled.operation_id,
                )
                .await
        }
        .await;
        match updated {
            Ok(updated) => {
                self.ensure_committed(
                    &context,
                    tenant_id,
                    OPERATION,
                    journaled.operation_id,
                    "reship",
                )
                .await?;
                Ok(updated)
            }
            Err(error) => {
                self.mark_local_persistence_reconciliation(
                    &context,
                    tenant_id,
                    OPERATION,
                    journaled.operation_id,
                    "reship",
                )
                .await;
                Err(reconciliation_error(&context, OPERATION, "reship", &error))
            }
        }
    }

    async fn cancel_fulfillment(
        &self,
        context: PortContext,
        request: CancelAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        self.cancel_fulfillment_command(context, request, false)
            .await
    }
    async fn cancel_pending_fulfillment(
        &self,
        context: PortContext,
        request: CancelAdminFulfillmentRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        self.cancel_fulfillment_command(context, request, true)
            .await
    }
    async fn retry_local_persistence(
        &self,
        context: PortContext,
        request: RetryLocalFulfillmentPersistenceRequest,
    ) -> Result<FulfillmentResponse, PortError> {
        self.retry_local_persistence_impl(context, request).await
    }

    async fn quarantine_stale_provider_operations(
        &self,
        context: PortContext,
        request: QuarantineStaleFulfillmentOperationsRequest,
    ) -> Result<u64, PortError> {
        const OPERATION: &str = "quarantine_stale_provider_operations";
        require_provider_reconciliation_operator(
            &context,
            "fulfillment.provider_quarantine_forbidden",
        )?;
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        let request = QuarantineStaleFulfillmentOperationsRequest::new(
            request.stale_after_seconds,
            request.limit,
        );
        let cutoff =
            chrono::Utc::now() - chrono::Duration::seconds(request.stale_after_seconds as i64);
        crate::FulfillmentProviderOperationRecovery::new(self.service.database().clone())
            .quarantine_stale_executing(tenant_id, cutoff, request.limit)
            .await
            .map_err(|error| map_fulfillment_error(&context, OPERATION, error))
    }

    async fn resolve_provider_operation(
        &self,
        context: PortContext,
        request: ResolveFulfillmentProviderOperationRequest,
    ) -> Result<crate::FulfillmentReconciliationOperation, PortError> {
        const OPERATION: &str = "resolve_provider_operation";
        require_provider_reconciliation_operator(
            &context,
            "fulfillment.provider_resolution_forbidden",
        )?;
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        if request.operation_id.is_nil() {
            return Err(PortError::validation(
                "fulfillment.operation_id_nil",
                "provider operation id must not be nil",
            ));
        }
        let recovery =
            crate::FulfillmentProviderOperationRecovery::new(self.service.database().clone());
        let operation = match request.resolution {
            FulfillmentProviderResolution::Failed { reason } => {
                recovery
                    .resolve_unknown_as_failed_snapshot(tenant_id, request.operation_id, reason)
                    .await
            }
            FulfillmentProviderResolution::Succeeded { provider_result } => {
                let reference = provider_result.external_reference.clone();
                let saved = serde_json::to_value(provider_result).map_err(|_| {
                    PortError::invariant_violation(
                        "fulfillment.reconciliation_encoding_failed",
                        "provider result could not be encoded safely",
                    )
                })?;
                recovery
                    .resolve_unknown_as_succeeded_snapshot(
                        tenant_id,
                        request.operation_id,
                        reference,
                        saved,
                    )
                    .await
            }
        };
        operation
            .map(Into::into)
            .map_err(|error| map_fulfillment_error(&context, OPERATION, error))
    }
}

impl InProcessFulfillmentAdminCommandPort {
    async fn cancel_fulfillment_command(
        &self,
        context: PortContext,
        request: CancelAdminFulfillmentRequest,
        require_pending: bool,
    ) -> Result<FulfillmentResponse, PortError> {
        const OPERATION: &str = "cancel_admin_fulfillment";
        let started = std::time::Instant::now();
        require_write_admission(&context, OPERATION)?;
        let tenant_id = parse_tenant_id(&context, OPERATION)?;
        if request.fulfillment_id.is_nil() {
            let error =
                PortError::validation("fulfillment.validation", "fulfillment_id must not be nil");
            log_port_error(&context, OPERATION, "fulfillment_id", &error);
            return Err(error);
        }
        tracing::debug!(
            owner = "rustok_fulfillment",
            operation = OPERATION,
            correlation_id = %context.correlation_id,
            fulfillment_id = %request.fulfillment_id,
            boundary = ADMIN_COMMAND_BOUNDARY,
            "executing cancel fulfillment command"
        );
        request.input.validate().map_err(|_| {
            PortError::validation(
                "fulfillment.validation",
                "fulfillment cancellation request is invalid",
            )
        })?;
        let current = self
            .service
            .get_fulfillment(tenant_id, request.fulfillment_id)
            .await
            .map_err(|error| map_fulfillment_error(&context, OPERATION, error))?;
        let provider_id = self
            .provider_id_for_fulfillment(&context, OPERATION, tenant_id, &current)
            .await?;
        let CancelFulfillmentInput { reason, metadata } = request.input;
        let provider_request = operation_request(
            &context,
            tenant_id,
            request.fulfillment_id,
            merge_metadata(
                metadata.clone(),
                serde_json::json!({
                    "commerce_orchestration": {
                        "operation": "cancel",
                        "required_status": require_pending.then_some("pending"),
                        "reason": reason
                    }
                }),
            )?,
        )?;
        let execution_context = crate::shipment_stock::remaining_stock_context(&context, started)?;
        let journaled = self
            .execute_provider_operation(
                &execution_context,
                OPERATION,
                provider_id.as_str(),
                "cancel",
                provider_request,
                Some((ShipmentStockAction::Restore, None)),
                require_pending.then_some("pending"),
            )
            .await?;
        if journaled.committed {
            // The initial projection may predate a concurrent owner commit. Journal replay
            // acknowledges retained effects, not that earlier potentially Pending snapshot.
            crate::shipment_stock::remaining_stock_context(&context, started)?;
            return self
                .service
                .get_fulfillment(tenant_id, request.fulfillment_id)
                .await
                .map_err(|error| map_fulfillment_error(&context, OPERATION, error));
        }

        let input = CancelFulfillmentInput { reason, metadata };
        let updated = match journaled.prepared_stock {
            Some(prepared) => {
                self.service
                    .cancel_fulfillment_with_prepared_provider_result(
                        prepared,
                        input,
                        journaled.result.metadata.clone(),
                        journaled.operation_id,
                    )
                    .await
            }
            None => {
                self.service
                    .cancel_fulfillment_with_provider_result(
                        crate::shipment_stock::remaining_stock_context(&context, started)?,
                        request.fulfillment_id,
                        input,
                        journaled.result.metadata.clone(),
                        journaled.operation_id,
                    )
                    .await
            }
        };
        match updated {
            Ok(updated) => {
                self.ensure_committed(
                    &context,
                    tenant_id,
                    OPERATION,
                    journaled.operation_id,
                    "cancel",
                )
                .await?;
                Ok(updated)
            }
            Err(error) => {
                self.mark_local_persistence_reconciliation(
                    &context,
                    tenant_id,
                    OPERATION,
                    journaled.operation_id,
                    "cancel",
                )
                .await;
                if matches!(&error, FulfillmentError::OwnerPort(_)) {
                    Err(map_fulfillment_error(&context, OPERATION, error).with_retryable(false))
                } else {
                    Err(reconciliation_error(&context, OPERATION, "cancel", &error))
                }
            }
        }
    }
}

#[derive(Serialize)]
enum ProgressCommand {
    Deliver(DeliverAdminFulfillmentRequest),
    Reopen(ReopenAdminFulfillmentRequest),
}

struct JournaledProviderResult {
    operation_id: Uuid,
    result: FulfillmentProviderOperationResult,
    committed: bool,
    prepared_stock: Option<PreparedFulfillmentStock>,
}

impl InProcessFulfillmentAdminCommandPort {
    async fn execute_progress_command(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        command: ProgressCommand,
    ) -> Result<FulfillmentResponse, PortError> {
        let started = std::time::Instant::now();
        use rustok_outbox_storage::idempotency::{self, Admission, OwnerOperationScope};
        let operation = match &command {
            ProgressCommand::Deliver(_) => "deliver_admin_fulfillment",
            ProgressCommand::Reopen(_) => "reopen_admin_fulfillment",
        };
        let key = context.idempotency_key.as_deref().ok_or_else(|| {
            PortError::validation(
                "fulfillment.idempotency_key_missing",
                "fulfillment progress requires immutable caller identity",
            )
        })?;
        let lease = match idempotency::admit(
            self.service.database(),
            OwnerOperationScope::Tenant(tenant_id),
            "fulfillment",
            key,
            operation,
            &command,
        )
        .await?
        {
            Admission::Run(lease) => lease,
            Admission::Replay(response) => {
                return serde_json::from_value(response).map_err(|_| {
                    PortError::invariant_violation(
                        "fulfillment.progress_receipt_invalid",
                        "stored fulfillment progress response is invalid",
                    )
                });
            }
            Admission::ReplayError(error) => return Err(error),
        };
        let remaining = crate::shipment_stock::remaining_stock_context(context, started)
            .map_err(FulfillmentError::OwnerPort);
        let result = match remaining {
            Err(error) => Err(error),
            Ok(remaining) => match command {
                ProgressCommand::Deliver(request) => {
                    self.service
                        .deliver_fulfillment_with_receipt(
                            remaining,
                            request.fulfillment_id,
                            request.input,
                            lease,
                        )
                        .await
                }
                ProgressCommand::Reopen(request) => {
                    self.service
                        .reopen_fulfillment_with_receipt(
                            remaining,
                            request.fulfillment_id,
                            request.input,
                            lease,
                        )
                        .await
                }
            },
        }
        .map_err(|error| map_fulfillment_error(context, operation, error));
        if let Err(error) = &result {
            let checkpoint = if error.retryable {
                idempotency::release_retryable(self.service.database(), lease, error).await
            } else {
                let code = if !error.code.is_empty()
                    && error.code.len() <= 191
                    && error
                        .code
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
                {
                    error.code.as_str()
                } else {
                    "fulfillment.owner_boundary_refused"
                };
                let retained = PortError::new(
                    error.kind.clone(),
                    code,
                    "fulfillment progress requires owner reconciliation",
                    false,
                );
                idempotency::fail(self.service.database(), lease, &retained).await
            };
            if checkpoint.is_err() {
                tracing::error!(
                    owner = "rustok_fulfillment",
                    operation,
                    receipt_checkpoint_failed = true,
                    boundary = ADMIN_COMMAND_BOUNDARY,
                    "fulfillment progress receipt disposition requires reconciliation"
                );
            }
        }
        result
    }

    async fn execute_provider_operation(
        &self,
        context: &PortContext,
        owner_operation: &'static str,
        provider_id: &str,
        operation: &'static str,
        request: FulfillmentProviderOperationRequest,
        stock_request: Option<(
            ShipmentStockAction,
            Option<Vec<crate::dto::FulfillmentItemQuantityInput>>,
        )>,
        required_status: Option<&'static str>,
    ) -> Result<JournaledProviderResult, PortError> {
        let started = std::time::Instant::now();
        let idempotency_key = request
            .idempotency_key
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                PortError::validation(
                    "fulfillment.provider_idempotency_key_missing",
                    "fulfillment provider operation requires idempotency identity",
                )
            })?
            .to_string();
        let request_payload = serde_json::to_value(&request).map_err(|_| {
            PortError::validation(
                "fulfillment.provider_request_invalid",
                "fulfillment provider request could not be normalized",
            )
        })?;
        let journal_operation = self
            .operation_journal
            .begin(BeginProviderOperation {
                tenant_id: request.tenant_id,
                fulfillment_id: request.fulfillment_id,
                operation: operation.to_string(),
                provider_id: provider_id.to_string(),
                idempotency_key,
                request_payload,
            })
            .await
            .map_err(|error| map_fulfillment_error(context, owner_operation, error))?;

        if matches!(
            journal_operation.status.as_str(),
            PROVIDER_OPERATION_COMMITTED
                | PROVIDER_OPERATION_SUCCEEDED
                | PROVIDER_OPERATION_RECONCILIATION_REQUIRED
        ) {
            if journal_operation.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED {
                return Err(PortError::conflict(
                    "fulfillment.reconciliation_required",
                    "fulfillment provider operation requires reconciliation",
                ));
            }
            let result = deserialize_provider_result(&journal_operation)?;
            return Ok(JournaledProviderResult {
                operation_id: journal_operation.id,
                result,
                committed: journal_operation.status == PROVIDER_OPERATION_COMMITTED,
                prepared_stock: None,
            });
        }
        if journal_operation.status == crate::services::provider_operation::PROVIDER_OPERATION_ERROR
        {
            return Err(PortError::conflict(
                "fulfillment.reconciliation_required",
                "legacy provider error does not prove a known-not-invoked outcome; reconcile the original operation",
            ));
        }
        if journal_operation.status == PROVIDER_OPERATION_EXECUTING {
            return Err(PortError::conflict(
                "fulfillment.provider_operation_in_progress",
                "fulfillment provider operation is already executing",
            ));
        }

        let preparation_context = crate::shipment_stock::remaining_stock_context(context, started)?;
        // This owner registry snapshot is immutable for the call. Missing/unsupported/
        // unavailable adapters are known-uninvoked, not ambiguous external outcomes.
        self.provider_registry
            .executable_provider(
                provider_id,
                if operation == "reship" {
                    "ship"
                } else {
                    operation
                },
            )
            .map_err(|error| map_fulfillment_error(context, owner_operation, error))?;
        let prepared_stock = match stock_request {
            Some((action, items)) => Some(
                self.service
                    .prepare_shipment_stock_with_status(
                        preparation_context,
                        request.fulfillment_id,
                        action,
                        items.as_deref(),
                        required_status,
                    )
                    .await
                    .map_err(|error| map_fulfillment_error(context, owner_operation, error))?,
            ),
            None => None,
        };
        if self
            .operation_journal
            .claim_execution_with_stock_scope(
                request.tenant_id,
                journal_operation.id,
                prepared_stock.as_ref().map(|prepared| &prepared.scope),
            )
            .await
            .map_err(|error| map_fulfillment_error(context, owner_operation, error))?
            .is_none()
        {
            let current = self
                .operation_journal
                .get(request.tenant_id, journal_operation.id)
                .await
                .map_err(|error| map_fulfillment_error(context, owner_operation, error))?;
            if matches!(
                current.status.as_str(),
                PROVIDER_OPERATION_COMMITTED
                    | PROVIDER_OPERATION_SUCCEEDED
                    | PROVIDER_OPERATION_RECONCILIATION_REQUIRED
            ) {
                if current.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED {
                    return Err(PortError::conflict(
                        "fulfillment.reconciliation_required",
                        "fulfillment provider operation requires reconciliation",
                    ));
                }
                let result = deserialize_provider_result(&current)?;
                return Ok(JournaledProviderResult {
                    operation_id: current.id,
                    result,
                    committed: current.status == PROVIDER_OPERATION_COMMITTED,
                    prepared_stock: None,
                });
            }
            return Err(PortError::conflict(
                "fulfillment.provider_operation_in_progress",
                "fulfillment provider operation is already executing",
            ));
        }

        // Claim may have waited on the parent lock. A pre-claim budget is not authority
        // to invoke a carrier later. This branch is the only known-not-invoked release.
        let provider_context = match prepared_stock
            .as_ref()
            .map(|prepared| prepared.remaining_context())
            .unwrap_or_else(|| crate::shipment_stock::remaining_stock_context(context, started))
        {
            Ok(context) => context,
            Err(error) => {
                if self
                    .operation_journal
                    .release_uninvoked_claim(request.tenant_id, journal_operation.id)
                    .await
                    .is_err()
                {
                    return Err(PortError::conflict(
                        "fulfillment.reconciliation_required",
                        "provider was not invoked, but its claim release needs owner reconciliation",
                    ));
                }
                return Err(error);
            }
        };

        let tenant_id = request.tenant_id;
        let deadline = Duration::from_millis(provider_context.deadline_ms.unwrap_or_default());
        let provider_result = match operation {
            "ship" | "reship" => {
                tokio::time::timeout(
                    deadline,
                    self.provider_registry.execute_ship(provider_id, request),
                )
                .await
            }
            "cancel" => {
                tokio::time::timeout(
                    deadline,
                    self.provider_registry.execute_cancel(provider_id, request),
                )
                .await
            }
            _ => {
                return Err(PortError::validation(
                    "fulfillment.provider_operation_invalid",
                    "unsupported fulfillment provider operation",
                ));
            }
        };
        let provider_result = match provider_result {
            Ok(result) => result,
            Err(_) => {
                if let Err(checkpoint_error) = self
                    .operation_journal
                    .mark_execution_reconciliation_required(
                        tenant_id,
                        journal_operation.id,
                        None,
                        None,
                        "fulfillment provider operation exceeded its declared deadline; external outcome is unknown",
                    )
                    .await
                {
                    tracing::error!(
                        boundary = ADMIN_COMMAND_BOUNDARY,
                        owner_operation,
                        operation,
                        provider_operation_id_non_nil = !journal_operation.id.is_nil(),
                        checkpoint_failed = true,
                        internal_code = %map_fulfillment_error_without_context(checkpoint_error).code,
                        "provider deadline reconciliation could not be checkpointed"
                    );
                    return Err(PortError::unavailable(
                        "fulfillment.provider_journal_failed",
                        "fulfillment provider operation could not be safely checkpointed",
                    ));
                }
                return Err(PortError::conflict(
                    "fulfillment.reconciliation_required",
                    "fulfillment provider operation exceeded its deadline and requires reconciliation",
                ));
            }
        };
        let provider_result = match provider_result {
            Ok(result) => result,
            Err(FulfillmentError::ProviderResultInvalid(reason)) => {
                if let Err(checkpoint_error) = self
                    .operation_journal
                    .mark_execution_reconciliation_required(
                        tenant_id,
                        journal_operation.id,
                        None,
                        None,
                        format!(
                            "fulfillment provider returned an invalid result after execution: {reason}"
                        ),
                    )
                    .await
                {
                    tracing::error!(
                        boundary = ADMIN_COMMAND_BOUNDARY,
                        owner_operation,
                        operation,
                        provider_operation_id_non_nil = !journal_operation.id.is_nil(),
                        checkpoint_failed = true,
                        internal_code = %map_fulfillment_error_without_context(checkpoint_error).code,
                        "fulfillment provider invalid-result reconciliation could not be checkpointed"
                    );
                    return Err(PortError::unavailable(
                        "fulfillment.provider_journal_failed",
                        "fulfillment provider operation could not be safely checkpointed",
                    ));
                }
                return Err(PortError::conflict(
                    "fulfillment.reconciliation_required",
                    "fulfillment provider returned an invalid result and requires reconciliation",
                ));
            }
            Err(error) => {
                if let Err(checkpoint_error) = self
                    .operation_journal
                    .mark_provider_error(
                        tenant_id,
                        journal_operation.id,
                        "fulfillment.provider_operation_failed",
                    )
                    .await
                {
                    tracing::error!(
                        boundary = ADMIN_COMMAND_BOUNDARY,
                        owner_operation,
                        operation,
                        provider_operation_id_non_nil = !journal_operation.id.is_nil(),
                        checkpoint_failed = true,
                        internal_code = %map_fulfillment_error_without_context(checkpoint_error).code,
                        "fulfillment provider-error checkpoint could not be persisted"
                    );
                    return Err(PortError::unavailable(
                        "fulfillment.provider_journal_failed",
                        "fulfillment provider operation could not be safely checkpointed",
                    ));
                }
                return Err(map_fulfillment_error(context, owner_operation, error));
            }
        };

        let result_payload = serde_json::to_value(&provider_result).map_err(|_| {
            PortError::invariant_violation(
                "fulfillment.provider_result_invalid",
                "fulfillment provider result could not be normalized",
            )
        })?;
        let checkpoint = self
            .operation_journal
            .mark_provider_succeeded(
                tenant_id,
                journal_operation.id,
                provider_result.external_reference.clone(),
                result_payload,
            )
            .await
            .map_err(|error| map_fulfillment_error(context, owner_operation, error))?;

        if checkpoint.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED {
            return Err(PortError::conflict(
                "fulfillment.reconciliation_required",
                "provider outcome is retained after quarantine; explicitly reconcile local persistence",
            ).with_retryable(false));
        }
        Ok(JournaledProviderResult {
            operation_id: journal_operation.id,
            result: provider_result,
            committed: checkpoint.status == PROVIDER_OPERATION_COMMITTED,
            prepared_stock,
        })
    }

    async fn provider_id_for_fulfillment(
        &self,
        context: &PortContext,
        owner_operation: &'static str,
        tenant_id: Uuid,
        fulfillment: &FulfillmentResponse,
    ) -> Result<String, PortError> {
        let key = context.idempotency_key.as_deref().ok_or_else(|| {
            PortError::validation(
                "fulfillment.idempotency_key_missing",
                "lifecycle caller identity is required",
            )
        })?;
        if let Some(saved) = self
            .operation_journal
            .find_fulfillment_key(tenant_id, fulfillment.id, key)
            .await
            .map_err(|error| map_fulfillment_error(context, owner_operation, error))?
        {
            return Ok(saved.provider_id);
        }
        match fulfillment.shipping_option_id {
            Some(shipping_option_id) => self
                .service
                .get_shipping_option(tenant_id, shipping_option_id, None, None)
                .await
                .map(|option| option.provider_id)
                .map_err(|error| map_fulfillment_error(context, owner_operation, error)),
            None => Ok(MANUAL_FULFILLMENT_PROVIDER_ID.to_string()),
        }
    }

    async fn mark_local_persistence_reconciliation(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        owner_operation: &'static str,
        operation_id: Uuid,
        operation: &'static str,
    ) {
        let checkpoint = self
            .operation_journal
            .mark_reconciliation_required(
                tenant_id,
                operation_id,
                format!("fulfillment.local_{operation}_persistence_failed"),
            )
            .await;
        tracing::error!(
            owner = "rustok_fulfillment",
            operation = owner_operation,
            provider_operation = operation,
            correlation_id = %context.correlation_id,
            operation_id_non_nil = !operation_id.is_nil(),
            checkpoint_failed = checkpoint.is_err(),
            boundary = ADMIN_COMMAND_BOUNDARY,
            "fulfillment provider operation succeeded but local persistence did not complete"
        );
    }

    async fn ensure_committed(
        &self,
        context: &PortContext,
        tenant_id: Uuid,
        owner_operation: &'static str,
        operation_id: Uuid,
        operation: &'static str,
    ) -> Result<(), PortError> {
        let current = self
            .operation_journal
            .get(tenant_id, operation_id)
            .await
            .map_err(|error| map_fulfillment_error(context, owner_operation, error))?;
        if current.status == PROVIDER_OPERATION_COMMITTED {
            return Ok(());
        }
        if let Err(commit_error) = self
            .operation_journal
            .mark_committed(tenant_id, operation_id)
            .await
        {
            tracing::error!(
                boundary = ADMIN_COMMAND_BOUNDARY,
                owner_operation,
                operation,
                provider_operation_id_non_nil = !operation_id.is_nil(),
                commit_failed = true,
                internal_code = %map_fulfillment_error_without_context(commit_error).code,
                "fulfillment provider operation journal commit failed"
            );
            if let Err(checkpoint_error) = self
                .operation_journal
                .mark_reconciliation_required(
                    tenant_id,
                    operation_id,
                    format!("fulfillment.local_{operation}_journal_commit_failed"),
                )
                .await
            {
                tracing::error!(
                    boundary = ADMIN_COMMAND_BOUNDARY,
                    owner_operation,
                    operation,
                    provider_operation_id_non_nil = !operation_id.is_nil(),
                    checkpoint_failed = true,
                    internal_code = %map_fulfillment_error_without_context(checkpoint_error).code,
                    "fulfillment provider journal reconciliation marker could not be persisted"
                );
            }
            return Err(PortError::conflict(
                "fulfillment.reconciliation_required",
                "fulfillment operation completed but its journal could not be committed",
            ));
        }
        Ok(())
    }
}

fn require_write_admission(
    context: &PortContext,
    operation: &'static str,
) -> Result<(), PortError> {
    context
        .require_policy(PortCallPolicy::write())
        .inspect_err(|error| {
            log_port_error(context, operation, "policy", error);
        })?;
    context.require_write_semantics().inspect_err(|error| {
        log_port_error(context, operation, "write_semantics", error);
    })
}

fn parse_tenant_id(context: &PortContext, operation: &'static str) -> Result<Uuid, PortError> {
    let raw = context.tenant_id.trim();
    let tenant_id = Uuid::parse_str(raw).map_err(|_| {
        let error = PortError::validation(
            "fulfillment.tenant_id_invalid",
            "fulfillment command tenant context is invalid",
        );
        log_port_error(context, operation, "tenant_id", &error);
        error
    })?;
    if tenant_id.is_nil() {
        let error = PortError::validation(
            "fulfillment.tenant_id_invalid",
            "fulfillment command tenant context must not be nil",
        );
        log_port_error(context, operation, "tenant_id", &error);
        return Err(error);
    }
    Ok(tenant_id)
}

fn require_provider_reconciliation_operator(
    context: &PortContext,
    code: &'static str,
) -> Result<(), PortError> {
    context.require_deadline_semantics()?;
    let permission = rustok_api::Permission::FULFILLMENTS_MANAGE.to_string();
    if !context.claims.contains(&permission) || context.actor.id.trim().is_empty() {
        return Err(PortError::forbidden(
            code,
            "fulfillments:manage and an actor are required for provider reconciliation",
        ));
    }
    Ok(())
}

fn map_fulfillment_error(
    context: &PortContext,
    operation: &'static str,
    error: FulfillmentError,
) -> PortError {
    let error_variant = fulfillment_error_variant(&error);
    let mapped = match error {
        FulfillmentError::Validation(_) => {
            PortError::validation("fulfillment.validation", "fulfillment request is invalid")
        }
        FulfillmentError::ProviderResultInvalid(_) => PortError::conflict(
            "fulfillment.reconciliation_required",
            "fulfillment provider result requires reconciliation",
        ),
        FulfillmentError::ShippingOptionNotFound(_) => PortError::not_found(
            "fulfillment.shipping_option_not_found",
            "shipping option was not found",
        ),
        FulfillmentError::FulfillmentNotFound(_) => {
            PortError::not_found("fulfillment.not_found", "fulfillment was not found")
        }
        FulfillmentError::InvalidTransition { .. } => PortError::conflict(
            "fulfillment.invalid_transition",
            "fulfillment lifecycle conflicts with the requested operation",
        ),
        FulfillmentError::ShippingOptionTranslationRevisionConflict(_) => PortError::conflict(
            "fulfillment.shipping_option_translation_revision_conflict",
            "shipping option translation revision conflicts with the current state",
        ),
        error @ FulfillmentError::OwnerPort(_) => map_fulfillment_error_without_context(error),
        FulfillmentError::Database(_) => PortError::unavailable(
            "fulfillment.database_unavailable",
            "fulfillment storage is temporarily unavailable",
        ),
    };
    tracing::warn!(
        owner = "rustok_fulfillment",
        operation,
        correlation_id = %context.correlation_id,
        tenant_id_length = context.tenant_id.chars().count(),
        actor_id_length = context.actor.id.chars().count(),
        channel_present = context.channel.is_some(),
        locale_length = context.locale.chars().count(),
        deadline_ms = ?context.deadline_ms,
        error_variant,
        public_code = if error_variant == "owner_port" { "fulfillment.owner_boundary_refused" } else { mapped.code.as_str() },
        retryable = mapped.retryable,
        boundary = ADMIN_COMMAND_BOUNDARY,
        "fulfillment admin command returned a bounded owner error"
    );
    mapped
}

fn reconciliation_error(
    context: &PortContext,
    owner_operation: &'static str,
    provider_operation: &'static str,
    error: &FulfillmentError,
) -> PortError {
    tracing::error!(
        owner = "rustok_fulfillment",
        operation = owner_operation,
        provider_operation,
        correlation_id = %context.correlation_id,
        error_variant = fulfillment_error_variant(error),
        boundary = ADMIN_COMMAND_BOUNDARY,
        "fulfillment provider operation requires reconciliation after local persistence failure"
    );
    PortError::conflict(
        "fulfillment.reconciliation_required",
        "fulfillment operation requires reconciliation",
    )
}

fn fulfillment_error_variant(error: &FulfillmentError) -> &'static str {
    match error {
        FulfillmentError::Validation(_) => "validation",
        FulfillmentError::ProviderResultInvalid(_) => "provider_result_invalid",
        FulfillmentError::ShippingOptionNotFound(_) => "shipping_option_not_found",
        FulfillmentError::FulfillmentNotFound(_) => "fulfillment_not_found",
        FulfillmentError::ShippingOptionTranslationRevisionConflict(_) => {
            "shipping_option_translation_revision_conflict"
        }
        FulfillmentError::InvalidTransition { .. } => "invalid_transition",
        FulfillmentError::OwnerPort(_) => "owner_port",
        FulfillmentError::Database(_) => "database",
    }
}

fn log_port_error(
    context: &PortContext,
    operation: &'static str,
    admission: &'static str,
    error: &PortError,
) {
    tracing::warn!(
        owner = "rustok_fulfillment",
        operation,
        admission,
        correlation_id = %context.correlation_id,
        tenant_id_length = context.tenant_id.chars().count(),
        actor_id_length = context.actor.id.chars().count(),
        channel_present = context.channel.is_some(),
        locale_length = context.locale.chars().count(),
        deadline_ms = ?context.deadline_ms,
        code = %error.code,
        retryable = error.retryable,
        boundary = ADMIN_COMMAND_BOUNDARY,
        "fulfillment admin command admission failed"
    );
}

fn operation_request(
    context: &PortContext,
    tenant_id: Uuid,
    fulfillment_id: Uuid,
    metadata: Value,
) -> Result<FulfillmentProviderOperationRequest, PortError> {
    validate_provider_operation_metadata(&metadata)?;

    let idempotency_key = context
        .idempotency_key
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            PortError::validation(
                "fulfillment.provider_idempotency_key_missing",
                "fulfillment provider operation requires caller-owned idempotency identity",
            )
        })?;

    if idempotency_key.len() > 191 {
        return Err(PortError::validation(
            "fulfillment.provider_idempotency_key_invalid",
            "fulfillment provider idempotency identity is too long",
        ));
    }

    Ok(FulfillmentProviderOperationRequest {
        tenant_id,
        fulfillment_id,
        idempotency_key: Some(idempotency_key.to_string()),
        metadata,
    })
}

fn deserialize_provider_result(
    operation: &provider_operation::Model,
) -> Result<FulfillmentProviderOperationResult, PortError> {
    let value = operation.provider_result.clone().ok_or_else(|| {
        PortError::invariant_violation(
            "fulfillment.provider_result_missing",
            "fulfillment provider operation has no persisted provider result",
        )
    })?;
    crate::services::provider_operation::validate_provider_result_for_operation(
        operation,
        operation.provider_reference.clone(),
        &value,
    )
    .map_err(|_| {
        PortError::invariant_violation(
            "fulfillment.provider_result_invalid",
            "retained provider result contradicts its owner identity or safety contract",
        )
    })?;
    serde_json::from_value(value).map_err(|_| {
        PortError::invariant_violation(
            "fulfillment.provider_result_invalid",
            "fulfillment provider operation has an invalid persisted provider result",
        )
    })
}

fn validate_provider_operation_metadata(metadata: &Value) -> Result<(), PortError> {
    if !metadata.is_object() {
        return Err(PortError::validation(
            "fulfillment.provider_metadata_invalid",
            "fulfillment provider metadata must be a JSON object",
        ));
    }
    validate_provider_metadata_safety(metadata).map_err(|_| {
        PortError::validation(
            "fulfillment.provider_metadata_invalid",
            "fulfillment provider metadata contains restricted sensitive fields",
        )
    })?;
    Ok(())
}

fn merge_metadata(current: Value, patch: Value) -> Result<Value, PortError> {
    validate_provider_operation_metadata(&current)?;
    validate_provider_operation_metadata(&patch)?;

    match (current, patch) {
        (Value::Object(mut current), Value::Object(patch)) => {
            for (key, value) in patch {
                current.insert(key, value);
            }
            Ok(Value::Object(current))
        }
        // INVARIANT: validate_provider_operation_metadata guarantees current and patch are JSON objects.
        _ => Err(PortError::validation(
            "fulfillment.invalid_metadata",
            "metadata must be a JSON object",
        )),
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::{PortActor, PortErrorKind};

    use super::*;

    #[test]
    fn invalid_provider_result_maps_to_reconciliation_conflict() {
        let context = PortContext::new(
            "tenant-1",
            PortActor::user("actor-1"),
            "en",
            "commerce-admin-fulfillment:ship:test",
        );

        let error = map_fulfillment_error(
            &context,
            "ship_admin_fulfillment",
            FulfillmentError::ProviderResultInvalid(
                "tracking number exceeds 100 characters".into(),
            ),
        );

        assert!(matches!(error.kind, PortErrorKind::Conflict));
        assert_eq!(error.code, "fulfillment.reconciliation_required");
        assert!(!error.retryable);
    }

    #[test]
    fn provider_operation_uses_caller_owned_idempotency_key() {
        let context = PortContext::new(
            "tenant-1",
            PortActor::user("actor-1"),
            "en",
            "commerce-admin-fulfillment:ship:test",
        )
        .with_idempotency_key("caller-owned-key");

        let request = operation_request(
            &context,
            Uuid::new_v4(),
            Uuid::new_v4(),
            serde_json::json!({"example": "value"}),
        )
        .expect("caller-owned key should produce provider request");

        assert_eq!(request.idempotency_key.as_deref(), Some("caller-owned-key"));
    }

    #[test]
    fn provider_operation_rejects_missing_idempotency_key() {
        let context = PortContext::new(
            "tenant-1",
            PortActor::user("actor-1"),
            "en",
            "commerce-admin-fulfillment:ship:test",
        );

        let error = operation_request(
            &context,
            Uuid::new_v4(),
            Uuid::new_v4(),
            serde_json::json!({"example": "value"}),
        )
        .expect_err("missing caller-owned key must fail closed");

        assert!(matches!(error.kind, PortErrorKind::Validation));
        assert_eq!(error.code, "fulfillment.provider_idempotency_key_missing");
    }

    #[test]
    fn provider_operation_rejects_non_object_metadata_before_execution() {
        let context = PortContext::new(
            "tenant-1",
            PortActor::user("actor-1"),
            "en",
            "commerce-admin-fulfillment:ship:test",
        )
        .with_idempotency_key("caller-owned-key");

        let error = operation_request(&context, Uuid::new_v4(), Uuid::new_v4(), Value::Null)
            .expect_err("provider metadata must be structured before execution");

        assert!(matches!(error.kind, PortErrorKind::Validation));
        assert_eq!(error.code, "fulfillment.provider_metadata_invalid");
    }

    #[test]
    fn merge_metadata_rejects_scalar_inputs_instead_of_replacing_them() {
        let error = merge_metadata(
            serde_json::json!("legacy scalar"),
            serde_json::json!({
                "commerce_orchestration": {
                    "operation": "ship"
                }
            }),
        )
        .expect_err("scalar metadata must not be silently replaced");

        assert!(matches!(error.kind, PortErrorKind::Validation));
        assert_eq!(error.code, "fulfillment.provider_metadata_invalid");
    }
}
