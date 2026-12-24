use std::collections::HashMap;

use chrono::Utc;
use rustok_api::{PortActor, PortContext};
use rustok_core::generate_id;
use rustok_inventory::return_restock::in_process_return_restock_port;
use rustok_inventory_ports::InventoryReturnRestockPort;
use rustok_order::dto::OrderReturnResponse;
use rustok_order::error::OrderError;
use rustok_order::{OrderReadPort, ReadOrderReturnProjectionRequest};
use rustok_payment::{PaymentAdminReadPort, PaymentAdminRefundCommandPort};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect, Set, TransactionTrait, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::entities::{return_completion_command, return_completion_operation};

use super::post_order::{PostOrderOrchestrationError, PostOrderOrchestrationResult};
use super::return_completion_operation::{
    ReturnCompletionOperationStage, ReturnCompletionOperationStatus,
};
use super::return_completion_orchestration as core;

#[derive(Debug, Clone)]
pub struct ListReturnCompletionOperationsInput {
    pub page: u64,
    pub per_page: u64,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReturnCompletionOperationResponse {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub return_id: Uuid,
    pub request_hash: String,
    pub status: String,
    pub stage: String,
    pub refund_id: Option<Uuid>,
    pub order_change_id: Option<Uuid>,
    pub attempt_count: i32,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<chrono::DateTime<Utc>>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub requested_by_actor_id: Option<Uuid>,
    pub retry_count: i32,
    pub last_retry_actor_id: Option<Uuid>,
    pub last_retry_at: Option<chrono::DateTime<Utc>>,
    pub can_retry: bool,
    pub requires_reconciliation: bool,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: chrono::DateTime<Utc>,
    pub completed_at: Option<chrono::DateTime<Utc>>,
}

/// Durable return-completion facade.
///
/// The immutable command inbox and pending execution operation are committed in
/// one database transaction before the core orchestration may claim a lease or
/// execute provider/owner effects.
pub struct ReturnCompletionOrchestrationService {
    db: DatabaseConnection,
    return_restock_port: std::sync::Arc<dyn InventoryReturnRestockPort>,
    native_restock_available: bool,
    order_read_port: std::sync::Arc<dyn OrderReadPort>,
    order_post_order_command_port: std::sync::Arc<dyn rustok_order::OrderPostOrderCommandPort>,
    payment_admin_read_port: std::sync::Arc<dyn PaymentAdminReadPort>,
    payment_admin_refund_command_port: std::sync::Arc<dyn PaymentAdminRefundCommandPort>,
}

impl ReturnCompletionOrchestrationService {
    pub fn new(
        db: DatabaseConnection,
        events: rustok_core::events::TransactionalEventBus,
        order_read_port: std::sync::Arc<dyn OrderReadPort>,
        order_post_order_command_port: std::sync::Arc<dyn rustok_order::OrderPostOrderCommandPort>,
        payment_admin_read_port: std::sync::Arc<dyn PaymentAdminReadPort>,
        payment_admin_refund_command_port: std::sync::Arc<dyn PaymentAdminRefundCommandPort>,
        inventory_reference: rustok_inventory::InventoryProductAvailabilityRuntime,
    ) -> Self {
        // Restock and native shipment share the embedded Inventory ledger.
        // Do not let recovery choose a different owner mid-operation.
        let native_restock_available = inventory_reference.has_native_reference();
        let return_restock_port =
            in_process_return_restock_port(inventory_reference, db.clone(), events);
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
        input: core::CompleteReturnResolutionInput,
    ) -> PostOrderOrchestrationResult<OrderReturnResponse> {
        if tenant_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if return_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "return_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            boundary = "commerce_return_completion_recovery",
            %tenant_id,
            %actor_id,
            %return_id,
            "recovering return completion"
        );
        validate_completion_shape(&input)?;
        self.read_return_for_admission(tenant_id, actor_id, return_id)
            .await?;
        let request_payload = completion_request_payload(&input);
        let request_hash = completion_request_hash(&request_payload)?;
        self.admit_command_and_operation(
            tenant_id,
            actor_id,
            return_id,
            request_hash.as_str(),
            request_payload,
        )
        .await?;

        self.core_service()
            .complete_return(tenant_id, actor_id, return_id, input)
            .await
    }

    pub async fn retry_operation(
        &self,
        tenant_id: Uuid,
        retry_actor_id: Uuid,
        operation_id: Uuid,
    ) -> PostOrderOrchestrationResult<OrderReturnResponse> {
        if tenant_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if operation_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "operation_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            boundary = "commerce_return_completion_recovery",
            %tenant_id,
            %retry_actor_id,
            %operation_id,
            "retrying return completion operation"
        );
        let operation = return_completion_operation::Entity::find_by_id(operation_id)
            .filter(return_completion_operation::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                PostOrderOrchestrationError::Validation(format!(
                    "return completion operation {operation_id} was not found"
                ))
            })?;

        ensure_operator_retry_allowed(&operation)?;
        let command = return_completion_command::Entity::find()
            .filter(return_completion_command::Column::TenantId.eq(tenant_id))
            .filter(return_completion_command::Column::ReturnId.eq(operation.return_id))
            .one(&self.db)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                PostOrderOrchestrationError::Validation(format!(
                    "return completion operation {operation_id} has no durable command snapshot"
                ))
            })?;
        if command.request_hash != operation.request_hash {
            return Err(PostOrderOrchestrationError::Validation(format!(
                "return completion operation {operation_id} command hash does not match its execution journal"
            )));
        }

        let input: core::CompleteReturnResolutionInput = serde_json::from_value(
            command.request_payload.clone(),
        )
        .map_err(|error| {
            PostOrderOrchestrationError::Validation(format!(
                "return completion operation {operation_id} command snapshot is invalid: {error}"
            ))
        })?;
        validate_completion_shape(&input)?;
        self.record_retry(tenant_id, command.id, retry_actor_id)
            .await?;

        self.core_service()
            .complete_return(
                tenant_id,
                command.requested_by_actor_id,
                operation.return_id,
                input,
            )
            .await
    }

    pub async fn get_operation(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> PostOrderOrchestrationResult<ReturnCompletionOperationResponse> {
        if tenant_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        if operation_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "operation_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            boundary = "commerce_return_completion_recovery",
            %tenant_id,
            %operation_id,
            "getting return completion operation"
        );
        let operation = return_completion_operation::Entity::find_by_id(operation_id)
            .filter(return_completion_operation::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                PostOrderOrchestrationError::Validation(format!(
                    "return completion operation {operation_id} was not found"
                ))
            })?;
        let command = return_completion_command::Entity::find()
            .filter(return_completion_command::Column::TenantId.eq(tenant_id))
            .filter(return_completion_command::Column::ReturnId.eq(operation.return_id))
            .one(&self.db)
            .await
            .map_err(storage_error)?;
        Ok(map_operation(operation, command.as_ref()))
    }

    pub async fn list_operations(
        &self,
        tenant_id: Uuid,
        input: ListReturnCompletionOperationsInput,
    ) -> PostOrderOrchestrationResult<(Vec<ReturnCompletionOperationResponse>, u64)> {
        if tenant_id.is_nil() {
            return Err(PostOrderOrchestrationError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            boundary = "commerce_return_completion_recovery",
            %tenant_id,
            page = input.page,
            per_page = input.per_page,
            status = ?input.status,
            "listing return completion operations"
        );
        let page = input.page.max(1);
        let per_page = input.per_page.clamp(1, 100);
        let mut query = return_completion_operation::Entity::find()
            .filter(return_completion_operation::Column::TenantId.eq(tenant_id));
        if let Some(status) = input.status {
            let status = normalize_status_filter(status.as_str())?;
            query = query.filter(return_completion_operation::Column::Status.eq(status));
        }

        let total = query.clone().count(&self.db).await.map_err(storage_error)?;
        let operations = query
            .order_by_desc(return_completion_operation::Column::UpdatedAt)
            .offset(pagination_offset(page, per_page))
            .limit(per_page)
            .all(&self.db)
            .await
            .map_err(storage_error)?;
        let return_ids = operations
            .iter()
            .map(|operation| operation.return_id)
            .collect::<Vec<_>>();
        let commands = if return_ids.is_empty() {
            Vec::new()
        } else {
            return_completion_command::Entity::find()
                .filter(return_completion_command::Column::TenantId.eq(tenant_id))
                .filter(return_completion_command::Column::ReturnId.is_in(return_ids))
                .all(&self.db)
                .await
                .map_err(storage_error)?
        };
        let commands = commands
            .into_iter()
            .map(|command| (command.return_id, command))
            .collect::<HashMap<_, _>>();

        Ok((
            operations
                .into_iter()
                .map(|operation| {
                    let command = commands.get(&operation.return_id);
                    map_operation(operation, command)
                })
                .collect(),
            total,
        ))
    }

    fn core_service(&self) -> core::ReturnCompletionOrchestrationService {
        core::ReturnCompletionOrchestrationService::new(
            self.db.clone(),
            self.return_restock_port.clone(),
            self.order_read_port.clone(),
            self.order_post_order_command_port.clone(),
            self.payment_admin_read_port.clone(),
            self.payment_admin_refund_command_port.clone(),
            self.native_restock_available,
        )
    }

    async fn read_return_for_admission(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
    ) -> PostOrderOrchestrationResult<OrderReturnResponse> {
        self.order_read_port
            .read_order_return_projection(
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::user(actor_id.to_string()),
                    "en",
                    format!("commerce-return-completion:admit:return:{}", return_id),
                )
                .with_deadline(std::time::Duration::from_secs(3)),
                ReadOrderReturnProjectionRequest { return_id },
            )
            .await
            .map_err(|error| PostOrderOrchestrationError::OwnerPort {
                owner: "rustok_order",
                error,
            })
    }

    async fn admit_command_and_operation(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        return_id: Uuid,
        request_hash: &str,
        request_payload: Value,
    ) -> PostOrderOrchestrationResult<(
        return_completion_command::Model,
        return_completion_operation::Model,
    )> {
        let txn = self.db.begin().await.map_err(storage_error)?;
        let existing_command = return_completion_command::Entity::find()
            .filter(return_completion_command::Column::TenantId.eq(tenant_id))
            .filter(return_completion_command::Column::ReturnId.eq(return_id))
            .one(&txn)
            .await
            .map_err(storage_error)?;
        let existing_operation = return_completion_operation::Entity::find()
            .filter(return_completion_operation::Column::TenantId.eq(tenant_id))
            .filter(return_completion_operation::Column::ReturnId.eq(return_id))
            .one(&txn)
            .await
            .map_err(storage_error)?;

        if let Some(existing) = existing_command.as_ref() {
            ensure_same_command(existing, request_hash, &request_payload)?;
        }
        if let Some(existing) = existing_operation.as_ref() {
            ensure_same_operation(existing, request_hash)?;
        }

        let now = Utc::now();
        let command = match existing_command {
            Some(existing) => existing,
            None => {
                let inserted = return_completion_command::ActiveModel {
                    id: Set(generate_id()),
                    tenant_id: Set(tenant_id),
                    return_id: Set(return_id),
                    request_hash: Set(request_hash.to_string()),
                    request_payload: Set(request_payload.clone()),
                    requested_by_actor_id: Set(actor_id),
                    retry_count: Set(0),
                    last_retry_actor_id: Set(None),
                    last_retry_at: Set(None),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(&txn)
                .await;
                match inserted {
                    Ok(model) => model,
                    Err(error) if is_unique_constraint(&error) => {
                        txn.rollback().await.map_err(storage_error)?;
                        return self
                            .load_existing_admission(
                                tenant_id,
                                return_id,
                                request_hash,
                                &request_payload,
                            )
                            .await;
                    }
                    Err(error) => return Err(storage_error(error)),
                }
            }
        };

        let operation = match existing_operation {
            Some(existing) => existing,
            None => {
                let inserted = return_completion_operation::ActiveModel {
                    id: Set(generate_id()),
                    tenant_id: Set(tenant_id),
                    return_id: Set(return_id),
                    request_hash: Set(request_hash.to_string()),
                    status: Set(ReturnCompletionOperationStatus::Pending
                        .as_str()
                        .to_string()),
                    stage: Set(ReturnCompletionOperationStage::Created.as_str().to_string()),
                    refund_id: Set(None),
                    order_change_id: Set(None),
                    attempt_count: Set(0),
                    lease_owner: Set(None),
                    lease_expires_at: Set(None),
                    last_error_code: Set(None),
                    last_error_message: Set(None),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                    completed_at: Set(None),
                }
                .insert(&txn)
                .await;
                match inserted {
                    Ok(model) => model,
                    Err(error) if is_unique_constraint(&error) => {
                        txn.rollback().await.map_err(storage_error)?;
                        return self
                            .load_existing_admission(
                                tenant_id,
                                return_id,
                                request_hash,
                                &request_payload,
                            )
                            .await;
                    }
                    Err(error) => return Err(storage_error(error)),
                }
            }
        };

        txn.commit().await.map_err(storage_error)?;
        Ok((command, operation))
    }

    async fn load_existing_admission(
        &self,
        tenant_id: Uuid,
        return_id: Uuid,
        request_hash: &str,
        request_payload: &Value,
    ) -> PostOrderOrchestrationResult<(
        return_completion_command::Model,
        return_completion_operation::Model,
    )> {
        let command = return_completion_command::Entity::find()
            .filter(return_completion_command::Column::TenantId.eq(tenant_id))
            .filter(return_completion_command::Column::ReturnId.eq(return_id))
            .one(&self.db)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                PostOrderOrchestrationError::Validation(format!(
                    "return {return_id} command admission raced but no command was committed"
                ))
            })?;
        let operation = return_completion_operation::Entity::find()
            .filter(return_completion_operation::Column::TenantId.eq(tenant_id))
            .filter(return_completion_operation::Column::ReturnId.eq(return_id))
            .one(&self.db)
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                PostOrderOrchestrationError::Validation(format!(
                    "return {return_id} command admission raced but no operation was committed"
                ))
            })?;
        ensure_same_command(&command, request_hash, request_payload)?;
        ensure_same_operation(&operation, request_hash)?;
        Ok((command, operation))
    }

    async fn record_retry(
        &self,
        tenant_id: Uuid,
        command_id: Uuid,
        retry_actor_id: Uuid,
    ) -> PostOrderOrchestrationResult<()> {
        let now = Utc::now().fixed_offset();
        let result = return_completion_command::Entity::update_many()
            .col_expr(
                return_completion_command::Column::RetryCount,
                sea_orm::sea_query::ExprTrait::add(
                    Expr::col(return_completion_command::Column::RetryCount),
                    1,
                ),
            )
            .col_expr(
                return_completion_command::Column::LastRetryActorId,
                Expr::value(Some(retry_actor_id)),
            )
            .col_expr(
                return_completion_command::Column::LastRetryAt,
                Expr::value(Some(now)),
            )
            .col_expr(
                return_completion_command::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(return_completion_command::Column::TenantId.eq(tenant_id))
            .filter(return_completion_command::Column::Id.eq(command_id))
            .exec(&self.db)
            .await
            .map_err(storage_error)?;
        if result.rows_affected != 1 {
            return Err(PostOrderOrchestrationError::Validation(format!(
                "return completion command {command_id} disappeared before retry"
            )));
        }
        Ok(())
    }
}

fn ensure_operator_retry_allowed(
    operation: &return_completion_operation::Model,
) -> PostOrderOrchestrationResult<()> {
    match operation.status.as_str() {
        "pending" | "retryable_error" => Ok(()),
        "executing"
            if operation
                .lease_expires_at
                .map(|expires_at| expires_at <= Utc::now().fixed_offset())
                .unwrap_or(true) =>
        {
            Ok(())
        }
        "completed" => Err(PostOrderOrchestrationError::Validation(format!(
            "return completion operation {} is already completed",
            operation.id
        ))),
        "reconciliation_required" => Err(PostOrderOrchestrationError::Validation(format!(
            "return completion operation {} requires reconciliation and cannot be retried automatically",
            operation.id
        ))),
        "failed" => Err(PostOrderOrchestrationError::Validation(format!(
            "return completion operation {} is terminally failed",
            operation.id
        ))),
        _ => Err(PostOrderOrchestrationError::Validation(format!(
            "return completion operation {} is currently leased and cannot be retried",
            operation.id
        ))),
    }
}

fn map_operation(
    operation: return_completion_operation::Model,
    command: Option<&return_completion_command::Model>,
) -> ReturnCompletionOperationResponse {
    let now = Utc::now().fixed_offset();
    let can_retry = command.is_some()
        && (matches!(operation.status.as_str(), "pending" | "retryable_error")
            || (operation.status == "executing"
                && operation
                    .lease_expires_at
                    .map(|expires_at| expires_at <= now)
                    .unwrap_or(true)));
    ReturnCompletionOperationResponse {
        id: operation.id,
        tenant_id: operation.tenant_id,
        return_id: operation.return_id,
        request_hash: operation.request_hash,
        status: operation.status.clone(),
        stage: operation.stage,
        refund_id: operation.refund_id,
        order_change_id: operation.order_change_id,
        attempt_count: operation.attempt_count,
        lease_owner: operation.lease_owner,
        lease_expires_at: operation
            .lease_expires_at
            .map(|value| value.with_timezone(&Utc)),
        last_error_message: safe_last_error_message(
            operation.last_error_code.as_deref(),
            operation.last_error_message.is_some(),
        ),
        last_error_code: operation.last_error_code,
        requested_by_actor_id: command.map(|value| value.requested_by_actor_id),
        retry_count: command.map(|value| value.retry_count).unwrap_or(0),
        last_retry_actor_id: command.and_then(|value| value.last_retry_actor_id),
        last_retry_at: command
            .and_then(|value| value.last_retry_at)
            .map(|value| value.with_timezone(&Utc)),
        can_retry,
        requires_reconciliation: operation.status == "reconciliation_required",
        created_at: operation.created_at.with_timezone(&Utc),
        updated_at: operation.updated_at.with_timezone(&Utc),
        completed_at: operation
            .completed_at
            .map(|value| value.with_timezone(&Utc)),
    }
}

fn pagination_offset(page: u64, per_page: u64) -> u64 {
    page.saturating_sub(1).saturating_mul(per_page)
}

fn safe_last_error_message(error_code: Option<&str>, has_error_message: bool) -> Option<String> {
    if !has_error_message {
        return None;
    }

    let message = match error_code {
        Some("return_completion_retryable") => "Return completion can be retried",
        Some("return_completion_reconciliation_required") => {
            "Return completion requires operator reconciliation"
        }
        Some("return_completion_failed") => "Return completion failed",
        _ => "Return completion encountered an error",
    };
    Some(message.to_string())
}

fn ensure_same_command(
    existing: &return_completion_command::Model,
    request_hash: &str,
    request_payload: &Value,
) -> PostOrderOrchestrationResult<()> {
    if existing.request_hash != request_hash || &existing.request_payload != request_payload {
        return Err(PostOrderOrchestrationError::Validation(format!(
            "return {} already has a different completion command",
            existing.return_id
        )));
    }
    Ok(())
}

fn ensure_same_operation(
    existing: &return_completion_operation::Model,
    request_hash: &str,
) -> PostOrderOrchestrationResult<()> {
    if existing.request_hash != request_hash {
        return Err(PostOrderOrchestrationError::Validation(format!(
            "return {} execution journal is already bound to another command",
            existing.return_id
        )));
    }
    Ok(())
}

fn normalize_status_filter(value: &str) -> PostOrderOrchestrationResult<String> {
    let value = value.trim().to_ascii_lowercase();
    if matches!(
        value.as_str(),
        "pending"
            | "executing"
            | "retryable_error"
            | "reconciliation_required"
            | "completed"
            | "failed"
    ) {
        return Ok(value);
    }
    Err(PostOrderOrchestrationError::Validation(
        "invalid return completion operation status filter".to_string(),
    ))
}

fn validate_completion_shape(
    input: &core::CompleteReturnResolutionInput,
) -> PostOrderOrchestrationResult<()> {
    // Reject a malformed restock decision before the command snapshot is durably admitted.
    super::return_restock::parse_restock_decision(&input.metadata)?;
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

fn completion_request_payload(input: &core::CompleteReturnResolutionInput) -> Value {
    serde_json::json!({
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
    })
}

fn completion_request_hash(payload: &Value) -> PostOrderOrchestrationResult<String> {
    let encoded = serde_json::to_vec(payload).map_err(|error| {
        PostOrderOrchestrationError::Validation(format!(
            "failed to hash return completion command: {error}"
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

fn storage_error(error: sea_orm::DbErr) -> PostOrderOrchestrationError {
    OrderError::Database(error).into()
}

fn is_unique_constraint(error: &sea_orm::DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    use super::*;

    fn input() -> core::CompleteReturnResolutionInput {
        core::CompleteReturnResolutionInput {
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
    fn command_payload_round_trips() {
        let mut value = input();
        value.refund = Some(core::CompleteReturnRefundInput {
            payment_collection_id: None,
            amount: Decimal::ONE,
            reason: Some("customer request".to_string()),
            metadata: serde_json::json!({"b": 2, "a": 1}),
            complete: true,
        });
        let payload = completion_request_payload(&value);
        let decoded: core::CompleteReturnResolutionInput =
            serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(completion_request_payload(&decoded), payload);
    }

    #[test]
    fn command_hash_is_stable_across_metadata_key_order() {
        let mut left = input();
        left.metadata = serde_json::json!({"b": 2, "a": 1});
        let mut right = input();
        right.metadata = serde_json::json!({"a": 1, "b": 2});
        assert_eq!(
            completion_request_hash(&completion_request_payload(&left)).unwrap(),
            completion_request_hash(&completion_request_payload(&right)).unwrap()
        );
    }
}

#[cfg(test)]
mod safety_tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn pagination_offset_saturates_on_extreme_page_values() {
        assert_eq!(pagination_offset(1, 100), 0);
        assert_eq!(pagination_offset(2, 100), 100);
        assert_eq!(pagination_offset(u64::MAX, 100), u64::MAX);
    }

    #[test]
    fn operator_response_redacts_persisted_error_detail() {
        let operation = return_completion_operation::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            return_id: Uuid::new_v4(),
            request_hash: "a".repeat(64),
            status: "retryable_error".to_string(),
            stage: "created".to_string(),
            refund_id: None,
            order_change_id: None,
            attempt_count: 1,
            lease_owner: None,
            lease_expires_at: None,
            last_error_code: Some("return_completion_retryable".to_string()),
            last_error_message: Some(
                "postgres relation return_completion_commands failed: secret backend detail"
                    .to_string(),
            ),
            created_at: Utc::now().into(),
            updated_at: Utc::now().into(),
            completed_at: None,
        };

        let response = map_operation(operation, None);
        assert_eq!(
            response.last_error_message.as_deref(),
            Some("Return completion can be retried")
        );
        assert!(
            !response
                .last_error_message
                .as_deref()
                .unwrap_or_default()
                .contains("postgres")
        );
    }
}
