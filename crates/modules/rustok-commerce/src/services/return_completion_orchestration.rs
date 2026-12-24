use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext, PortError, PortErrorKind};
use rustok_core::generate_id;
use rustok_inventory_ports::InventoryReturnRestockPort;
use rustok_order::dto::{
    CompleteOrderReturnInput, CreateOrderChangeInput, OrderChangeResponse, OrderReturnResponse,
};
use rustok_order::{
    CompleteOrderReturnRequest, CreateOrderChangeRequest, ListOrderChangeProjectionsRequest,
    OrderPostOrderCommandPort, OrderReadPort, ReadOrderChangeProjectionRequest,
    ReadOrderReturnProjectionRequest,
};
use rustok_payment::dto::{
    CompleteRefundInput, CreateRefundInput, PaymentCollectionResponse, PaymentCollectionStatusKind,
    RefundResponse, RefundStatusKind,
};
use rustok_payment::{
    CompleteAdminRefundRequest, CreateAdminRefundRequest, ListPaymentCollectionProjectionsRequest,
    PaymentAdminReadPort, PaymentAdminRefundCommandPort, ReadPaymentCollectionProjectionRequest,
    ReadRefundProjectionRequest,
};
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use super::post_order::{PostOrderOrchestrationError, PostOrderOrchestrationResult};
use super::return_completion_operation::{
    BeginReturnCompletionOperation, DEFAULT_RETURN_COMPLETION_LEASE_SECONDS,
    ReturnCompletionOperationCheckpoint, ReturnCompletionOperationError,
    ReturnCompletionOperationJournal, ReturnCompletionOperationStage,
};
use super::return_restock::{
    PreparedReturnRestock, apply_restock_plan, parse_restock_decision, prepare_restock_plan,
};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CompleteReturnResolutionInput {
    pub resolution_type: Option<String>,
    pub refund_id: Option<Uuid>,
    pub order_change_id: Option<Uuid>,
    pub refund: Option<CompleteReturnRefundInput>,
    pub exchange: Option<CompleteReturnExchangeInput>,
    pub claim: Option<CompleteReturnClaimInput>,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CompleteReturnRefundInput {
    pub payment_collection_id: Option<Uuid>,
    pub amount: Decimal,
    pub reason: Option<String>,
    pub metadata: Value,
    pub complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CompleteReturnExchangeInput {
    pub description: Option<String>,
    pub preview: Value,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CompleteReturnClaimInput {
    pub description: Option<String>,
    pub preview: Value,
    pub metadata: Value,
}

/// Coordinates completion of an existing return with an optional refund,
/// exchange, or claim resolution.
///
/// The complete command is validated and durably admitted before any provider
/// or owner side effect. Retries adopt previously created refund/order-change
/// identities and a completed owner return.
pub struct ReturnCompletionOrchestrationService {
    db: DatabaseConnection,
    return_restock_port: std::sync::Arc<dyn InventoryReturnRestockPort>,
    native_restock_available: bool,
    order_read_port: std::sync::Arc<dyn OrderReadPort>,
    order_post_order_command_port: std::sync::Arc<dyn OrderPostOrderCommandPort>,
    payment_admin_read_port: std::sync::Arc<dyn PaymentAdminReadPort>,
    payment_admin_refund_command_port: std::sync::Arc<dyn PaymentAdminRefundCommandPort>,
}

impl ReturnCompletionOrchestrationService {
    pub fn new(
        db: DatabaseConnection,
        return_restock_port: std::sync::Arc<dyn InventoryReturnRestockPort>,
        order_read_port: std::sync::Arc<dyn OrderReadPort>,
        order_post_order_command_port: std::sync::Arc<dyn OrderPostOrderCommandPort>,
        payment_admin_read_port: std::sync::Arc<dyn PaymentAdminReadPort>,
        payment_admin_refund_command_port: std::sync::Arc<dyn PaymentAdminRefundCommandPort>,
        native_restock_available: bool,
    ) -> Self {
        Self {
            db,
            return_restock_port,
            native_restock_available,
            order_read_port,
            order_post_order_command_port,
            payment_admin_read_port,
            payment_admin_refund_command_port,
        }
    }

    pub async fn complete_return(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        input: CompleteReturnResolutionInput,
    ) -> PostOrderOrchestrationResult<OrderReturnResponse> {
        if tenant_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if actor_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "actor_id must not be nil".to_string(),
            ));
        }
        if return_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "return_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            boundary = "commerce_return_completion_orchestration",
            %tenant_id,
            %actor_id,
            %return_id,
            "completing return resolution"
        );
        validate_completion_shape(&input)?;
        let request_hash = completion_request_hash(&input)?;
        let journal = ReturnCompletionOperationJournal::new(self.db.clone());
        let operation = journal
            .begin(BeginReturnCompletionOperation {
                tenant_id,
                return_id,
                request_hash,
            })
            .await
            .map_err(map_journal_error)?;
        match operation.status.as_str() {
            "completed" => {
                return self.read_return(tenant_id, actor_id, return_id).await;
            }
            "reconciliation_required" => {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "return completion operation {} requires reconciliation",
                    operation.id
                )));
            }
            "failed" => {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "return completion operation {} is terminally failed",
                    operation.id
                )));
            }
            _ => {}
        }

        let lease_owner = format!("return-completion:{}:{}", return_id, generate_id());
        let claimed = journal
            .claim_execution(
                tenant_id,
                operation.id,
                lease_owner.clone(),
                DEFAULT_RETURN_COMPLETION_LEASE_SECONDS,
            )
            .await
            .map_err(map_journal_error)?;
        let Some(claimed) = claimed else {
            let current = journal
                .get(tenant_id, operation.id)
                .await
                .map_err(map_journal_error)?;
            if current.status == "completed" {
                return self.read_return(tenant_id, actor_id, return_id).await;
            }
            return Err(PostOrderOrchestrationError::Validation(format!(
                "return completion operation {} is already executing or requires operator action",
                operation.id
            )));
        };

        let result = self
            .execute_claimed(
                &journal,
                tenant_id,
                actor_id,
                return_id,
                claimed,
                lease_owner.as_str(),
                input,
            )
            .await;

        match result {
            Ok(order_return) => {
                journal
                    .mark_completed(tenant_id, operation.id, lease_owner)
                    .await
                    .map_err(map_journal_error)?;
                Ok(order_return)
            }
            Err(error) => {
                self.record_failure(
                    &journal,
                    tenant_id,
                    operation.id,
                    lease_owner.as_str(),
                    &error,
                )
                .await?;
                Err(error)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_claimed(
        &self,
        journal: &ReturnCompletionOperationJournal,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        mut operation: crate::entities::return_completion_operation::Model,
        lease_owner: &str,
        input: CompleteReturnResolutionInput,
    ) -> PostOrderOrchestrationResult<OrderReturnResponse> {
        // Parsed before anything else: shape errors were already rejected at admission, so a
        // failure here would only mean a hash collision with different metadata.
        let restock = parse_restock_decision(&input.metadata)?;
        let mut current_return = self.read_return(tenant_id, actor_id, return_id).await?;
        // Correlate the entire saved Order/return selection before refund/change/completion
        // effects. Freeze these identities, never reprice or choose another allocation on retry.
        let restock_plan = prepare_restock_plan(
            self.order_read_port.as_ref(),
            self.read_context(
                tenant_id,
                actor_id,
                "read_order_line_inventory_bindings",
                return_id,
            ),
            tenant_id,
            &current_return,
            &restock,
        )
        .await?;
        if current_return.status == "completed" {
            // Owner completion may have landed before a crash; the restock decision still has
            // to be applied (inventory's ledger makes that idempotent).
            self.restock_returned_goods(
                tenant_id,
                actor_id,
                operation.id,
                &current_return,
                &restock_plan,
            )
            .await?;
            return Ok(current_return);
        }

        if restock_plan.requires_variant_reference() && !self.native_restock_available {
            return Err(PostOrderOrchestrationError::OwnerPort {
                owner: "rustok_inventory",
                error: rustok_api::PortError::unavailable(
                    "return_completion.inventory_transaction_unavailable",
                    "Return Inventory transaction capability is unavailable",
                ),
            });
        }

        let CompleteReturnResolutionInput {
            resolution_type,
            refund_id,
            order_change_id,
            refund,
            exchange,
            claim,
            metadata,
        } = input;
        let mut stage = ReturnCompletionOperationStage::from_str(operation.stage.as_str())
            .map_err(map_journal_error)?;

        self.validate_explicit_resolution_links(
            tenant_id,
            actor_id,
            &current_return,
            refund_id,
            order_change_id,
        )
        .await?;

        let mut owner_input = CompleteOrderReturnInput {
            resolution_type,
            refund_id,
            order_change_id,
            metadata: normalize_object_or_empty(metadata, "metadata")?,
        };

        if let Some(refund_input) = refund {
            let refund = self
                .resolve_refund(
                    journal,
                    tenant_id,
                    actor_id,
                    return_id,
                    &current_return,
                    &mut operation,
                    lease_owner,
                    stage,
                    refund_input,
                )
                .await?;
            stage = ReturnCompletionOperationStage::from_str(operation.stage.as_str())
                .map_err(map_journal_error)?;
            owner_input.resolution_type = Some("refund".to_string());
            owner_input.refund_id = Some(refund.id);
            owner_input.order_change_id = None;
        } else if let Some(exchange_input) = exchange {
            let order_change = self
                .resolve_order_change(
                    journal,
                    tenant_id,
                    actor_id,
                    return_id,
                    &current_return,
                    &mut operation,
                    lease_owner,
                    stage,
                    "exchange",
                    exchange_input.description,
                    exchange_input.preview,
                    exchange_input.metadata,
                )
                .await?;
            stage = ReturnCompletionOperationStage::from_str(operation.stage.as_str())
                .map_err(map_journal_error)?;
            owner_input.resolution_type = Some("exchange".to_string());
            owner_input.refund_id = None;
            owner_input.order_change_id = Some(order_change.id);
        } else if let Some(claim_input) = claim {
            let order_change = self
                .resolve_order_change(
                    journal,
                    tenant_id,
                    actor_id,
                    return_id,
                    &current_return,
                    &mut operation,
                    lease_owner,
                    stage,
                    "claim",
                    claim_input.description,
                    claim_input.preview,
                    claim_input.metadata,
                )
                .await?;
            stage = ReturnCompletionOperationStage::from_str(operation.stage.as_str())
                .map_err(map_journal_error)?;
            owner_input.resolution_type = Some("claim".to_string());
            owner_input.refund_id = None;
            owner_input.order_change_id = Some(order_change.id);
        }

        current_return = self.read_return(tenant_id, actor_id, return_id).await?;
        let completed = if current_return.status == "completed" {
            current_return
        } else {
            match self
                .complete_owner_return(tenant_id, actor_id, return_id, owner_input)
                .await
            {
                Ok(value) => value,
                Err(error) => {
                    let adopted = self.read_return(tenant_id, actor_id, return_id).await?;
                    if adopted.status == "completed" {
                        adopted
                    } else {
                        return Err(error);
                    }
                }
            }
        };

        // After owner completion, before the journal reaches `return_completed`: a retry of a
        // failed restock re-enters here with the return already completed.
        self.restock_returned_goods(tenant_id, actor_id, operation.id, &completed, &restock_plan)
            .await?;

        if stage != ReturnCompletionOperationStage::ReturnCompleted {
            journal
                .checkpoint(ReturnCompletionOperationCheckpoint {
                    tenant_id,
                    operation_id: operation.id,
                    lease_owner: lease_owner.to_string(),
                    expected_stage: stage,
                    next_stage: ReturnCompletionOperationStage::ReturnCompleted,
                    refund_id: None,
                    order_change_id: None,
                    lease_seconds: DEFAULT_RETURN_COMPLETION_LEASE_SECONDS,
                })
                .await
                .map_err(map_journal_error)?;
        }

        Ok(completed)
    }

    /// Applies the operator's `metadata.restock` decision to the completed return.
    async fn restock_returned_goods(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        completed: &OrderReturnResponse,
        plan: &PreparedReturnRestock,
    ) -> PostOrderOrchestrationResult<()> {
        apply_restock_plan(
            self.return_restock_port.as_ref(),
            self.write_context(
                tenant_id,
                actor_id,
                "restock_returned_items",
                completed.id,
                format!("return-completion:{operation_id}:restock"),
            ),
            completed,
            plan,
        )
        .await
        .map(|_| ())
    }

    async fn validate_explicit_resolution_links(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_return: &OrderReturnResponse,
        refund_id: Option<Uuid>,
        order_change_id: Option<Uuid>,
    ) -> PostOrderOrchestrationResult<()> {
        if let Some(refund_id) = refund_id {
            let refund = self.read_refund(tenant_id, actor_id, refund_id).await?;
            let collection = self
                .read_collection(tenant_id, actor_id, refund.payment_collection_id)
                .await?;
            if collection.order_id != Some(order_return.order_id) {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "refund {} is not attached to order {}",
                    refund_id, order_return.order_id
                )));
            }
        }

        if let Some(order_change_id) = order_change_id {
            let order_change = self
                .read_order_change(tenant_id, actor_id, order_change_id)
                .await?;
            if order_change.order_id != order_return.order_id {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "order change {} is not attached to order {}",
                    order_change_id, order_return.order_id
                )));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_refund(
        &self,
        journal: &ReturnCompletionOperationJournal,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        order_return: &OrderReturnResponse,
        operation: &mut crate::entities::return_completion_operation::Model,
        lease_owner: &str,
        stage: ReturnCompletionOperationStage,
        input: CompleteReturnRefundInput,
    ) -> PostOrderOrchestrationResult<RefundResponse> {
        let (refund, collection) = if let Some(refund_id) = operation.refund_id {
            let refund = self.read_refund(tenant_id, actor_id, refund_id).await?;
            let collection = self
                .read_collection(tenant_id, actor_id, refund.payment_collection_id)
                .await?;
            if collection.order_id != Some(order_return.order_id)
                || input
                    .payment_collection_id
                    .is_some_and(|id| id != collection.id)
            {
                return Err(unverified_completion_refund());
            }
            verify_completion_refund(&refund, &collection, input.amount)?;
            (refund, collection)
        } else {
            if stage != ReturnCompletionOperationStage::Created {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "return completion operation {} reached '{}' without a refund identity",
                    operation.id, operation.stage
                )));
            }

            let collection = self
                .resolve_payment_collection(
                    tenant_id,
                    actor_id,
                    operation.id,
                    order_return.order_id,
                    input.payment_collection_id,
                )
                .await?;

            let created = self
                .create_refund(
                    tenant_id,
                    actor_id,
                    collection.id,
                    format!("order_return:{return_id}:refund"),
                    CreateRefundInput {
                        amount: input.amount,
                        reason: input.reason,
                        metadata: normalize_object_or_empty(input.metadata, "refund.metadata")?,
                    },
                )
                .await?;

            verify_completion_refund(&created, &collection, input.amount)?;

            *operation = journal
                .checkpoint(ReturnCompletionOperationCheckpoint {
                    tenant_id,
                    operation_id: operation.id,
                    lease_owner: lease_owner.to_string(),
                    expected_stage: ReturnCompletionOperationStage::Created,
                    next_stage: ReturnCompletionOperationStage::ResolutionCreated,
                    refund_id: Some(created.id),
                    order_change_id: None,
                    lease_seconds: DEFAULT_RETURN_COMPLETION_LEASE_SECONDS,
                })
                .await
                .map_err(map_journal_error)?;

            (created, collection)
        };

        if input.complete && refund.status_kind() != RefundStatusKind::Refunded {
            let completed = self
                .complete_refund(
                    tenant_id,
                    actor_id,
                    refund.id,
                    CompleteRefundInput {
                        metadata: serde_json::json!({
                            "source": "order_return_completion",
                            "return_id": return_id,
                            "return_completion_operation_id": operation.id,
                        }),
                    },
                )
                .await?;
            verify_completion_refund(&completed, &collection, input.amount)?;
            if completed.id != refund.id || completed.status_kind() != RefundStatusKind::Refunded {
                return Err(unverified_completion_refund());
            }
            return Ok(completed);
        }

        Ok(refund)
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_order_change(
        &self,
        journal: &ReturnCompletionOperationJournal,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        order_return: &OrderReturnResponse,
        operation: &mut crate::entities::return_completion_operation::Model,
        lease_owner: &str,
        stage: ReturnCompletionOperationStage,
        change_type: &str,
        description: Option<String>,
        preview: Value,
        metadata: Value,
    ) -> PostOrderOrchestrationResult<OrderChangeResponse> {
        let order_change = if let Some(order_change_id) = operation.order_change_id {
            self.read_order_change(tenant_id, actor_id, order_change_id)
                .await?
        } else {
            if stage != ReturnCompletionOperationStage::Created {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "return completion operation {} reached '{}' without an order-change identity",
                    operation.id, operation.stage
                )));
            }

            if let Some(existing) = self
                .find_resolution_order_change(
                    tenant_id,
                    actor_id,
                    order_return.order_id,
                    operation.id,
                    change_type,
                )
                .await?
            {
                existing
            } else {
                self.create_order_change(
                    tenant_id,
                    actor_id,
                    operation.id,
                    order_return.order_id,
                    build_resolution_order_change(
                        change_type,
                        description,
                        preview,
                        metadata,
                        return_id,
                        operation.id,
                    )?,
                )
                .await?
            }
        };

        if stage == ReturnCompletionOperationStage::Created {
            *operation = journal
                .checkpoint(ReturnCompletionOperationCheckpoint {
                    tenant_id,
                    operation_id: operation.id,
                    lease_owner: lease_owner.to_string(),
                    expected_stage: ReturnCompletionOperationStage::Created,
                    next_stage: ReturnCompletionOperationStage::ResolutionCreated,
                    refund_id: None,
                    order_change_id: Some(order_change.id),
                    lease_seconds: DEFAULT_RETURN_COMPLETION_LEASE_SECONDS,
                })
                .await
                .map_err(map_journal_error)?;
        }

        Ok(order_change)
    }

    async fn find_resolution_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        order_id: Uuid,
        operation_id: Uuid,
        change_type: &str,
    ) -> PostOrderOrchestrationResult<Option<OrderChangeResponse>> {
        let page = self
            .list_order_changes(
                tenant_id,
                actor_id,
                ListOrderChangeProjectionsRequest {
                    page: 1,
                    per_page: 100,
                    order_id: Some(order_id),
                    status: None,
                    change_type: Some(change_type.to_string()),
                },
            )
            .await?;

        let operation_id = operation_id.to_string();
        Ok(page.items.into_iter().find(|change| {
            change
                .metadata
                .get("return_completion_operation_id")
                .and_then(Value::as_str)
                == Some(operation_id.as_str())
        }))
    }

    async fn resolve_payment_collection(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        order_id: Uuid,
        explicit_collection_id: Option<Uuid>,
    ) -> PostOrderOrchestrationResult<PaymentCollectionResponse> {
        if let Some(collection_id) = explicit_collection_id {
            let collection = self
                .read_collection(tenant_id, actor_id, collection_id)
                .await?;
            if collection.order_id != Some(order_id) {
                return Err(PostOrderOrchestrationError::Validation(format!(
                    "payment collection {} is not attached to order {}",
                    collection_id, order_id
                )));
            }
            return Ok(collection);
        }

        let page = self
            .payment_admin_read_port
            .list_payment_collection_projections(
                self.read_context(
                    tenant_id,
                    actor_id,
                    "list_payment_collections",
                    operation_id,
                ),
                implicit_refund_collection_request(order_id),
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_payment", error))?;

        let collection = page.items.into_iter().next().ok_or_else(|| {
            PostOrderOrchestrationError::Validation(format!(
                "order {} has no payment collection for return refund",
                order_id
            ))
        })?;
        if collection.id.is_nil()
            || collection.tenant_id != tenant_id
            || collection.order_id != Some(order_id)
            || collection.status_kind() != PaymentCollectionStatusKind::Captured
        {
            return Err(unverified_completion_refund());
        }
        Ok(collection)
    }

    fn read_context(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation: &'static str,
        resource_id: Uuid,
    ) -> PortContext {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::user(actor_id.to_string()),
            "en",
            format!("commerce-return-completion:{}:{}", operation, resource_id),
        )
        .with_deadline(std::time::Duration::from_secs(3))
    }

    fn write_context(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation: &'static str,
        resource_id: Uuid,
        idempotency_key: impl Into<String>,
    ) -> PortContext {
        self.read_context(tenant_id, actor_id, operation, resource_id)
            .with_idempotency_key(idempotency_key)
    }

    fn owner_port_error(
        &self,
        owner: &'static str,
        error: PortError,
    ) -> PostOrderOrchestrationError {
        PostOrderOrchestrationError::OwnerPort { owner, error }
    }

    async fn read_return(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
    ) -> PostOrderOrchestrationResult<OrderReturnResponse> {
        let response = self
            .order_read_port
            .read_order_return_projection(
                self.read_context(tenant_id, actor_id, "read_order_return", return_id),
                ReadOrderReturnProjectionRequest { return_id },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_order", error))?;
        // INVARIANT: cross-module order return contract validation ensures foreign return projection matches caller tenant.
        if response.tenant_id != tenant_id || response.id != return_id || response.order_id.is_nil()
        {
            return Err(self.owner_port_error(
                "rustok_order",
                PortError::invariant_violation(
                    "order.return_projection_identity_conflict",
                    "return owner response does not match the saved request identities",
                ),
            ));
        }
        Ok(response)
    }

    async fn read_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        change_id: Uuid,
    ) -> PostOrderOrchestrationResult<OrderChangeResponse> {
        self.order_read_port
            .read_order_change_projection(
                self.read_context(tenant_id, actor_id, "read_order_change", change_id),
                ReadOrderChangeProjectionRequest { change_id },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_order", error))
    }

    async fn list_order_changes(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        request: ListOrderChangeProjectionsRequest,
    ) -> PostOrderOrchestrationResult<rustok_order::OrderChangeProjectionPage> {
        self.order_read_port
            .list_order_change_projections(
                self.read_context(
                    tenant_id,
                    actor_id,
                    "list_order_changes",
                    request.order_id.unwrap_or(tenant_id),
                ),
                request,
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_order", error))
    }

    async fn create_order_change(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        operation_id: Uuid,
        order_id: Uuid,
        input: CreateOrderChangeInput,
    ) -> PostOrderOrchestrationResult<OrderChangeResponse> {
        self.order_post_order_command_port
            .create_change(
                self.write_context(
                    tenant_id,
                    actor_id,
                    "create_order_change",
                    order_id,
                    format!("return-completion:{}:order-change", operation_id),
                ),
                CreateOrderChangeRequest { order_id, input },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_order", error))
    }

    async fn complete_owner_return(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        input: CompleteOrderReturnInput,
    ) -> PostOrderOrchestrationResult<OrderReturnResponse> {
        self.order_post_order_command_port
            .complete_return(
                self.write_context(
                    tenant_id,
                    actor_id,
                    "complete_order_return",
                    return_id,
                    format!("return-completion:{}:complete", return_id),
                ),
                CompleteOrderReturnRequest { return_id, input },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_order", error))
    }

    async fn read_refund(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        refund_id: Uuid,
    ) -> PostOrderOrchestrationResult<RefundResponse> {
        let response = self
            .payment_admin_read_port
            .read_refund_projection(
                self.read_context(tenant_id, actor_id, "read_refund", refund_id),
                ReadRefundProjectionRequest { refund_id },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_payment", error))?;
        if response.id != refund_id
            || response.id.is_nil()
            || response.tenant_id != tenant_id
            || response.payment_collection_id.is_nil()
        {
            return Err(unverified_completion_refund());
        }
        Ok(response)
    }

    async fn read_collection(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        collection_id: Uuid,
    ) -> PostOrderOrchestrationResult<PaymentCollectionResponse> {
        let response = self
            .payment_admin_read_port
            .read_payment_collection_projection(
                self.read_context(
                    tenant_id,
                    actor_id,
                    "read_payment_collection",
                    collection_id,
                ),
                ReadPaymentCollectionProjectionRequest { collection_id },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_payment", error))?;
        if response.id != collection_id || response.id.is_nil() || response.tenant_id != tenant_id {
            return Err(unverified_completion_refund());
        }
        Ok(response)
    }

    async fn create_refund(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        collection_id: Uuid,
        creation_key: String,
        input: CreateRefundInput,
    ) -> PostOrderOrchestrationResult<RefundResponse> {
        self.payment_admin_refund_command_port
            .create_refund(
                self.write_context(
                    tenant_id,
                    actor_id,
                    "create_admin_refund",
                    collection_id,
                    creation_key.clone(),
                ),
                CreateAdminRefundRequest {
                    collection_id,
                    creation_key,
                    input,
                },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_payment", error))
    }

    async fn complete_refund(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        refund_id: Uuid,
        input: CompleteRefundInput,
    ) -> PostOrderOrchestrationResult<RefundResponse> {
        self.payment_admin_refund_command_port
            .complete_refund(
                self.write_context(
                    tenant_id,
                    actor_id,
                    "complete_admin_refund",
                    refund_id,
                    format!("return-completion:{}:complete-refund", refund_id),
                ),
                CompleteAdminRefundRequest { refund_id, input },
            )
            .await
            .map_err(|error| self.owner_port_error("rustok_payment", error))
    }

    async fn record_failure(
        &self,
        journal: &ReturnCompletionOperationJournal,
        tenant_id: Uuid,
        operation_id: Uuid,
        lease_owner: &str,
        error: &PostOrderOrchestrationError,
    ) -> PostOrderOrchestrationResult<()> {
        let message = bounded_failure_note(error);
        match failure_disposition(error) {
            FailureDisposition::Retryable => journal
                .mark_retryable(
                    tenant_id,
                    operation_id,
                    lease_owner,
                    "return_completion_retryable",
                    message,
                )
                .await
                .map_err(map_journal_error)?,
            FailureDisposition::Reconciliation => journal
                .mark_reconciliation_required(
                    tenant_id,
                    operation_id,
                    lease_owner,
                    "return_completion_reconciliation_required",
                    message,
                )
                .await
                .map_err(map_journal_error)?,
            FailureDisposition::Failed => journal
                .mark_failed(
                    tenant_id,
                    operation_id,
                    lease_owner,
                    "return_completion_failed",
                    message,
                )
                .await
                .map_err(map_journal_error)?,
        };
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureDisposition {
    Retryable,
    Reconciliation,
    Failed,
}

fn failure_disposition(error: &PostOrderOrchestrationError) -> FailureDisposition {
    match error {
        PostOrderOrchestrationError::OwnerPort { error, .. } => port_failure_disposition(error),
        PostOrderOrchestrationError::Order(_)
        | PostOrderOrchestrationError::Payment(_)
        | PostOrderOrchestrationError::PaymentOrchestration(_)
        | PostOrderOrchestrationError::Validation(_) => FailureDisposition::Failed,
    }
}

fn port_failure_disposition(error: &PortError) -> FailureDisposition {
    match error.kind {
        PortErrorKind::InvariantViolation => FailureDisposition::Reconciliation,
        _ if error.retryable => FailureDisposition::Retryable,
        // A false bit is not proof that an owner/resolution effect did not commit.
        // Park the same operation; never rotate identities or infer compensation authority.
        _ => FailureDisposition::Reconciliation,
    }
}

fn bounded_failure_note(error: &PostOrderOrchestrationError) -> String {
    match error {
        PostOrderOrchestrationError::OwnerPort { owner, error } => {
            let owner = match *owner {
                "rustok_order" => "order",
                "rustok_inventory" => "inventory",
                "rustok_payment" => "payment",
                "rustok_commerce" => "commerce",
                _ => "other",
            };
            // The journal is a bounded diagnostic projection, not another receipt. Preserve
            // the original typed error for the caller; never serialize its arbitrary payload.
            let code = match error.code.as_str() {
                "inventory.return_restock_identity_conflict"
                | "inventory.return_restock_allocation_unverified"
                | "inventory.return_restock_level_unverified"
                | "inventory.return_restock_location_archived"
                | "inventory.return_restock_item_missing"
                | "inventory.return_restock_quantity_overflow"
                | "inventory.return_restock_request_invalid"
                | "inventory.return_restock_batch_invalid"
                | "inventory.return_restock_outcome_conflict"
                | "inventory.return_restock_timeout"
                | "inventory.database_unavailable"
                | "inventory.variant_not_found"
                | "order.return_restock_binding_conflict"
                | "order.return_restock_item_limit"
                | "order.return_projection_identity_conflict"
                | "order.return_restock_binding_timeout"
                | "payment.return_completion_refund_scope_unverified"
                | "port.deadline_required"
                | "port.idempotency_key_required" => error.code.as_str(),
                _ => "owner_failure",
            };
            format!(
                "Return completion owner failure (owner={owner}, code={code}, kind={:?}, retryable={})",
                error.kind, error.retryable
            )
        }
        PostOrderOrchestrationError::Validation(_) => "Return completion validation failed".into(),
        PostOrderOrchestrationError::Order(_) => "Return completion Order boundary failed".into(),
        PostOrderOrchestrationError::Payment(_) => {
            "Return completion Payment boundary failed".into()
        }
        PostOrderOrchestrationError::PaymentOrchestration(_) => {
            "Return completion payment orchestration failed".into()
        }
    }
}

fn validate_completion_shape(
    input: &CompleteReturnResolutionInput,
) -> PostOrderOrchestrationResult<()> {
    if let Some(refund_id) = input.refund_id {
        if refund_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "refund_id must not be nil".to_string(),
            ));
        }
    }
    if let Some(order_change_id) = input.order_change_id {
        if order_change_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "order_change_id must not be nil".to_string(),
            ));
        }
    }
    if let Some(refund) = &input.refund {
        if let Some(payment_collection_id) = refund.payment_collection_id {
            if payment_collection_id.is_nil() {
                return Err(PostOrderOrchestrationError::Validation(
                    "payment_collection_id must not be nil".to_string(),
                ));
            }
        }
    }
    parse_restock_decision(&input.metadata)?;
    let helpers = usize::from(input.refund.is_some())
        + usize::from(input.exchange.is_some())
        + usize::from(input.claim.is_some());
    if helpers > 1 {
        return Err(PostOrderOrchestrationError::Validation(
            "refund, exchange, and claim helpers are mutually exclusive".to_string(),
        ));
    }
    if helpers > 0 && (input.refund_id.is_some() || input.order_change_id.is_some()) {
        return Err(PostOrderOrchestrationError::Validation(
            "resolution helpers cannot be combined with explicit refund_id or order_change_id"
                .to_string(),
        ));
    }

    let expected = if input.refund.is_some() {
        Some("refund")
    } else if input.exchange.is_some() {
        Some("exchange")
    } else if input.claim.is_some() {
        Some("claim")
    } else {
        None
    };
    if let (Some(expected), Some(actual)) = (expected, input.resolution_type.as_deref())
        && !actual.trim().eq_ignore_ascii_case(expected)
    {
        return Err(PostOrderOrchestrationError::Validation(format!(
            "{expected} helper requires resolution_type to be omitted or `{expected}`"
        )));
    }
    Ok(())
}

fn build_resolution_order_change(
    change_type: &str,
    description: Option<String>,
    preview: Value,
    metadata: Value,
    return_id: Uuid,
    operation_id: Uuid,
) -> PostOrderOrchestrationResult<CreateOrderChangeInput> {
    Ok(CreateOrderChangeInput {
        change_type: change_type.to_string(),
        description,
        preview: attach_return_order_change_context(preview, return_id, operation_id, change_type)?,
        metadata: attach_return_order_change_context(
            metadata,
            return_id,
            operation_id,
            change_type,
        )?,
    })
}

fn attach_return_order_change_context(
    value: Value,
    return_id: Uuid,
    operation_id: Uuid,
    change_type: &str,
) -> PostOrderOrchestrationResult<Value> {
    let mut object = match normalize_object_or_empty(value, "metadata")? {
        Value::Object(object) => object,
        _ => {
            return Err(PostOrderOrchestrationError::Validation(
                "normalize_object_or_empty did not return a JSON object".to_string(),
            ));
        }
    };
    object.insert(
        "order_return_id".to_string(),
        Value::String(return_id.to_string()),
    );
    object.insert(
        "return_completion_operation_id".to_string(),
        Value::String(operation_id.to_string()),
    );
    object.insert(
        "return_decision_action".to_string(),
        Value::String(change_type.to_string()),
    );
    object.insert(
        "return_decision_source".to_string(),
        Value::String("rustok-commerce".to_string()),
    );
    Ok(Value::Object(object))
}

fn completion_request_hash(
    input: &CompleteReturnResolutionInput,
) -> PostOrderOrchestrationResult<String> {
    let payload = serde_json::json!({
        "version": 1,
        "resolution_type": input.resolution_type.as_ref().map(|value| value.trim().to_ascii_lowercase()),
        "refund_id": input.refund_id,
        "order_change_id": input.order_change_id,
        "refund": input.refund.as_ref().map(|refund| serde_json::json!({
            "payment_collection_id": refund.payment_collection_id,
            "amount": refund.amount.normalize().to_string(),
            "reason": refund.reason,
            "metadata": canonical_json(&refund.metadata),
            "complete": refund.complete,
        })),
        "exchange": input.exchange.as_ref().map(|exchange| serde_json::json!({
            "description": exchange.description,
            "preview": canonical_json(&exchange.preview),
            "metadata": canonical_json(&exchange.metadata),
        })),
        "claim": input.claim.as_ref().map(|claim| serde_json::json!({
            "description": claim.description,
            "preview": canonical_json(&claim.preview),
            "metadata": canonical_json(&claim.metadata),
        })),
        "metadata": canonical_json(&input.metadata),
    });
    let encoded = serde_json::to_vec(&payload).map_err(|error| {
        PostOrderOrchestrationError::Validation(format!(
            "failed to hash return completion request: {error}"
        ))
    })?;
    Ok(Sha256::digest(encoded)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.iter().map(canonical_json).collect()),
        Value::Object(values) => {
            let mut keys = values.keys().collect::<Vec<_>>();
            keys.sort();
            let mut canonical = serde_json::Map::new();
            for key in keys {
                canonical.insert(key.clone(), canonical_json(&values[key]));
            }
            Value::Object(canonical)
        }
        value => value.clone(),
    }
}

fn normalize_object_or_empty(value: Value, field: &str) -> PostOrderOrchestrationResult<Value> {
    match value {
        Value::Null => Ok(serde_json::json!({})),
        Value::Object(_) => Ok(value),
        _ => Err(PostOrderOrchestrationError::Validation(format!(
            "{field} must be a JSON object"
        ))),
    }
}

fn map_journal_error(error: ReturnCompletionOperationError) -> PostOrderOrchestrationError {
    match error {
        ReturnCompletionOperationError::Database(_) => PostOrderOrchestrationError::OwnerPort {
            owner: "rustok_commerce.return_completion_operation",
            error: PortError::unavailable(
                "commerce.return_completion_operation_storage_unavailable",
                "return completion operation storage is temporarily unavailable",
            ),
        },
        ReturnCompletionOperationError::Conflict(_) => PostOrderOrchestrationError::OwnerPort {
            owner: "rustok_commerce.return_completion_operation",
            error: PortError::conflict(
                "commerce.return_completion_operation_conflict",
                "return completion operation conflicts with the current state",
            ),
        },
        ReturnCompletionOperationError::NotFound(_) => PostOrderOrchestrationError::OwnerPort {
            owner: "rustok_commerce.return_completion_operation",
            error: PortError::not_found(
                "commerce.return_completion_operation_not_found",
                "return completion operation was not found",
            ),
        },
        ReturnCompletionOperationError::Validation(message) => {
            PostOrderOrchestrationError::Validation(message)
        }
    }
}

fn unverified_completion_refund() -> PostOrderOrchestrationError {
    PostOrderOrchestrationError::OwnerPort {
        owner: "rustok_payment",
        error: PortError::invariant_violation(
            "payment.return_completion_refund_scope_unverified",
            "Payment returned an unverified refund for return completion",
        ),
    }
}

fn verify_completion_refund(
    refund: &RefundResponse,
    collection: &PaymentCollectionResponse,
    amount: Decimal,
) -> PostOrderOrchestrationResult<()> {
    if refund.id.is_nil()
        || refund.tenant_id != collection.tenant_id
        || refund.payment_collection_id != collection.id
        || refund.amount != amount
        || refund.currency_code != collection.currency_code
        || !matches!(
            refund.status_kind(),
            RefundStatusKind::Pending | RefundStatusKind::Refunded
        )
    {
        return Err(unverified_completion_refund());
    }
    Ok(())
}

fn implicit_refund_collection_request(order_id: Uuid) -> ListPaymentCollectionProjectionsRequest {
    ListPaymentCollectionProjectionsRequest {
        page: 1,
        per_page: 1,
        status: Some("captured".to_string()),
        order_id: Some(order_id),
        cart_id: None,
        customer_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> CompleteReturnResolutionInput {
        CompleteReturnResolutionInput {
            resolution_type: None,
            refund_id: None,
            order_change_id: None,
            refund: None,
            exchange: None,
            claim: None,
            metadata: Value::Null,
        }
    }

    #[test]
    fn conflicting_helpers_are_rejected_before_execution() {
        let mut value = input();
        value.refund = Some(CompleteReturnRefundInput {
            payment_collection_id: None,
            amount: Decimal::ONE,
            reason: None,
            metadata: Value::Null,
            complete: false,
        });
        value.exchange = Some(CompleteReturnExchangeInput {
            description: None,
            preview: Value::Null,
            metadata: Value::Null,
        });
        assert!(validate_completion_shape(&value).is_err());
    }

    #[test]
    fn helper_resolution_type_must_match() {
        let mut value = input();
        value.resolution_type = Some("claim".to_string());
        value.refund = Some(CompleteReturnRefundInput {
            payment_collection_id: None,
            amount: Decimal::ONE,
            reason: None,
            metadata: Value::Null,
            complete: false,
        });
        assert!(validate_completion_shape(&value).is_err());
    }

    #[test]
    fn request_hash_is_stable_across_metadata_key_order() {
        let mut left = input();
        left.metadata = serde_json::json!({"b": 2, "a": 1});
        let mut right = input();
        right.metadata = serde_json::json!({"a": 1, "b": 2});
        assert_eq!(
            completion_request_hash(&left).unwrap(),
            completion_request_hash(&right).unwrap()
        );
    }

    #[test]
    fn journal_database_errors_map_to_retryable_owner_failures() {
        let mapped = map_journal_error(ReturnCompletionOperationError::Database(
            sea_orm::DbErr::Custom("storage unavailable".to_string()),
        ));
        match mapped {
            PostOrderOrchestrationError::OwnerPort { error, .. } => {
                assert_eq!(error.kind, PortErrorKind::Unavailable);
                assert!(error.retryable);
                assert_eq!(
                    error.code,
                    "commerce.return_completion_operation_storage_unavailable"
                );
                assert_eq!(
                    error.message,
                    "the requested capability is temporarily unavailable"
                );
            }
            other => panic!("unexpected mapped error: {other:?}"),
        }
    }

    #[test]
    fn journal_conflicts_map_to_conflict_owner_failures() {
        let mapped = map_journal_error(ReturnCompletionOperationError::Conflict(
            "lease lost".to_string(),
        ));
        match mapped {
            PostOrderOrchestrationError::OwnerPort { error, .. } => {
                assert_eq!(error.kind, PortErrorKind::Conflict);
                assert!(!error.retryable);
                assert_eq!(error.code, "commerce.return_completion_operation_conflict");
                assert_eq!(
                    error.message,
                    "return completion operation conflicts with the current state"
                );
            }
            other => panic!("unexpected mapped error: {other:?}"),
        }
    }

    #[test]
    fn implicit_refund_collection_selection_requires_captured_payment() {
        let order_id = Uuid::new_v4();
        let request = implicit_refund_collection_request(order_id);
        assert_eq!(request.page, 1);
        assert_eq!(request.per_page, 1);
        assert_eq!(request.status.as_deref(), Some("captured"));
        assert_eq!(request.order_id, Some(order_id));
    }

    #[test]
    fn validate_completion_shape_rejects_nil_uuids() {
        let input = CompleteReturnResolutionInput {
            resolution_type: None,
            refund_id: Some(Uuid::nil()),
            order_change_id: None,
            refund: None,
            exchange: None,
            claim: None,
            metadata: serde_json::json!({}),
        };
        let err = validate_completion_shape(&input).unwrap_err();
        assert!(
            matches!(err, PostOrderOrchestrationError::Validation(msg) if msg.contains("refund_id"))
        );

        let input = CompleteReturnResolutionInput {
            resolution_type: None,
            refund_id: None,
            order_change_id: Some(Uuid::nil()),
            refund: None,
            exchange: None,
            claim: None,
            metadata: serde_json::json!({}),
        };
        let err = validate_completion_shape(&input).unwrap_err();
        assert!(
            matches!(err, PostOrderOrchestrationError::Validation(msg) if msg.contains("order_change_id"))
        );

        let input = CompleteReturnResolutionInput {
            resolution_type: None,
            refund_id: None,
            order_change_id: None,
            refund: Some(CompleteReturnRefundInput {
                payment_collection_id: Some(Uuid::nil()),
                amount: Decimal::ONE,
                reason: None,
                metadata: serde_json::json!({}),
                complete: false,
            }),
            exchange: None,
            claim: None,
            metadata: serde_json::json!({}),
        };
        let err = validate_completion_shape(&input).unwrap_err();
        assert!(
            matches!(err, PostOrderOrchestrationError::Validation(msg) if msg.contains("payment_collection_id"))
        );
    }
    #[test]
    fn non_retryable_owner_advice_parks_the_same_return_operation_without_no_effect_inference() {
        for kind in [
            PortErrorKind::Unavailable,
            PortErrorKind::Timeout,
            PortErrorKind::NotFound,
            PortErrorKind::Conflict,
        ] {
            let cause = PortError::new(kind, "owner.refused", "refused", false);
            assert_eq!(
                port_failure_disposition(&cause),
                FailureDisposition::Reconciliation
            );
        }
        assert_eq!(
            port_failure_disposition(&PortError::unavailable("owner.unavailable", "unavailable")),
            FailureDisposition::Retryable
        );
        let mut invariant = PortError::invariant_violation("owner.inconsistent", "inconsistent");
        invariant.retryable = true;
        assert_eq!(
            port_failure_disposition(&invariant),
            FailureDisposition::Reconciliation
        );
    }

    #[test]
    fn return_completion_journal_note_does_not_serialize_owner_error_or_untrusted_code() {
        let cause = PortError::new(
            PortErrorKind::Unavailable,
            "sentinel-private-owner-code",
            "sentinel-private-provider-message",
            false,
        );
        let original = cause.clone();
        let error = PostOrderOrchestrationError::OwnerPort {
            owner: "sentinel-private-owner-name",
            error: cause,
        };
        let note = bounded_failure_note(&error);
        assert!(!note.contains("sentinel-private"));
        assert!(note.contains("owner=other"));
        assert!(note.contains("retryable=false"));
        match error {
            PostOrderOrchestrationError::OwnerPort { error, .. } => assert_eq!(error, original),
            other => panic!("unexpected error: {other:?}"),
        }
        let archived = PortError::invariant_violation(
            "inventory.return_restock_location_archived",
            "saved return location needs reconciliation",
        );
        assert_eq!(
            port_failure_disposition(&archived),
            FailureDisposition::Reconciliation
        );
        let error = PostOrderOrchestrationError::OwnerPort {
            owner: "rustok_inventory",
            error: archived.clone(),
        };
        let note = bounded_failure_note(&error);
        assert!(note.contains("inventory.return_restock_location_archived"));
        assert!(note.contains("retryable=false"));
        match error {
            PostOrderOrchestrationError::OwnerPort { error, .. } => assert_eq!(error, archived),
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
