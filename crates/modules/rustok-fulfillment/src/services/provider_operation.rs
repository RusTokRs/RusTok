use chrono::{DateTime, FixedOffset, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait,
    sea_query::Expr,
};
use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

use rustok_core::generate_id;

use crate::entities::provider_operation;
use crate::error::{FulfillmentError, FulfillmentResult};
use crate::providers::{
    FULFILLMENT_TRACKING_NUMBER_MAX_LEN, FulfillmentProviderOperationResult,
    validate_durable_provider_payload, validate_optional_boundary_text, validate_provider_id,
    validate_provider_metadata_safety,
};

pub const PROVIDER_OPERATION_PENDING: &str = "pending";
pub const PROVIDER_OPERATION_EXECUTING: &str = "executing";
pub const PROVIDER_OPERATION_SUCCEEDED: &str = "provider_succeeded";
pub const PROVIDER_OPERATION_ERROR: &str = "provider_error";
pub const PROVIDER_OPERATION_RECONCILIATION_REQUIRED: &str = "reconciliation_required";
pub const PROVIDER_OPERATION_COMMITTED: &str = "committed";

#[derive(Clone, Debug)]
pub struct BeginProviderOperation {
    pub tenant_id: Uuid,
    pub fulfillment_id: Uuid,
    pub operation: String,
    pub provider_id: String,
    pub idempotency_key: String,
    pub request_payload: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderOperationSnapshot {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub fulfillment_id: Uuid,
    pub operation: String,
    pub provider_id: String,
    pub idempotency_key: String,
    pub status: String,
    pub request_payload: Value,
    pub provider_reference: Option<String>,
    pub provider_result: Option<Value>,
    pub error_message: Option<String>,
    pub created_at: DateTime<FixedOffset>,
    pub updated_at: DateTime<FixedOffset>,
    pub provider_completed_at: Option<DateTime<FixedOffset>>,
    pub committed_at: Option<DateTime<FixedOffset>>,
}

impl From<provider_operation::Model> for ProviderOperationSnapshot {
    fn from(model: provider_operation::Model) -> Self {
        Self {
            id: model.id,
            tenant_id: model.tenant_id,
            fulfillment_id: model.fulfillment_id,
            operation: model.operation,
            provider_id: model.provider_id,
            idempotency_key: model.idempotency_key,
            status: model.status,
            request_payload: model.request_payload,
            provider_reference: model.provider_reference,
            provider_result: model.provider_result,
            error_message: model.error_message,
            created_at: model.created_at,
            updated_at: model.updated_at,
            provider_completed_at: model.provider_completed_at,
            committed_at: model.committed_at,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCreateLabelOperation {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub fulfillment_id: Uuid,
    pub order_id: Uuid,
    pub provider_id: String,
    pub status: String,
    pub created_at: DateTime<FixedOffset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingCreateLabelSweepEntry {
    Ready(PendingCreateLabelOperation),
    Orphan {
        id: Uuid,
        tenant_id: Uuid,
        fulfillment_id: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCreateLabelOperationsPage {
    pub entries: Vec<PendingCreateLabelSweepEntry>,
    pub next_cursor: Option<(DateTime<FixedOffset>, Uuid)>,
}

#[derive(Clone)]
pub struct FulfillmentProviderOperationJournal {
    db: DatabaseConnection,
}

impl FulfillmentProviderOperationJournal {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn begin(
        &self,
        input: BeginProviderOperation,
    ) -> FulfillmentResult<provider_operation::Model> {
        let txn = self.db.begin().await?;
        let operation = self.begin_on_connection(&txn, input).await?;
        txn.commit().await?;
        Ok(operation)
    }

    pub(crate) async fn begin_in_txn(
        &self,
        txn: &DatabaseTransaction,
        input: BeginProviderOperation,
    ) -> FulfillmentResult<provider_operation::Model> {
        self.begin_on_connection(txn, input).await
    }

    async fn begin_on_connection<C>(
        &self,
        conn: &C,
        input: BeginProviderOperation,
    ) -> FulfillmentResult<provider_operation::Model>
    where
        C: ConnectionTrait,
    {
        let input = normalize_begin_input(input)?;

        // Both callers own a transaction. Serialize key admission across mutable providers,
        // not merely the historical (tenant, provider, key) unique-index namespace.
        if conn.get_database_backend() == sea_orm::DbBackend::Sqlite {
            conn.execute_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "UPDATE fulfillment_provider_operations SET updated_at = updated_at WHERE 0"
                    .to_owned(),
            ))
            .await?;
        }
        let parent = crate::entities::fulfillment::Entity::find_by_id(input.fulfillment_id)
            .filter(crate::entities::fulfillment::Column::TenantId.eq(input.tenant_id));
        let parent = if conn.get_database_backend() == sea_orm::DbBackend::Sqlite {
            parent
        } else {
            parent.lock_exclusive()
        };
        let fulfillment_exists = parent.one(conn).await?.is_some();
        if !fulfillment_exists {
            return Err(FulfillmentError::FulfillmentNotFound(input.fulfillment_id));
        }

        if let Some(existing) = find_fulfillment_key_on_connection(
            conn,
            input.tenant_id,
            input.fulfillment_id,
            &input.idempotency_key,
        )
        .await?
        {
            ensure_same_request(&existing, &input)?;
            return Ok(existing);
        }

        if let Some(existing) = provider_operation::Entity::find()
            .filter(provider_operation::Column::TenantId.eq(input.tenant_id))
            .filter(provider_operation::Column::ProviderId.eq(&input.provider_id))
            .filter(provider_operation::Column::IdempotencyKey.eq(&input.idempotency_key))
            .one(conn)
            .await?
        {
            ensure_same_request(&existing, &input)?;
            return Ok(existing);
        }

        let id = generate_id();
        let now = Utc::now();
        let insert = provider_operation::ActiveModel {
            id: Set(id),
            tenant_id: Set(input.tenant_id),
            fulfillment_id: Set(input.fulfillment_id),
            operation: Set(input.operation.clone()),
            provider_id: Set(input.provider_id.clone()),
            idempotency_key: Set(input.idempotency_key.clone()),
            status: Set(PROVIDER_OPERATION_PENDING.to_string()),
            request_payload: Set(input.request_payload.clone()),
            provider_reference: Set(None),
            provider_result: Set(None),
            error_message: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            provider_completed_at: Set(None),
            committed_at: Set(None),
        }
        .insert(conn)
        .await;

        match insert {
            Ok(model) => Ok(model),
            Err(insert_error) => Err(insert_error.into()),
        }
    }

    pub async fn get(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentResult<provider_operation::Model> {
        validate_operation_identity(tenant_id, operation_id)?;
        provider_operation::Entity::find_by_id(operation_id)
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| {
                FulfillmentError::Validation(format!(
                    "fulfillment provider operation {operation_id} not found for tenant {tenant_id}"
                ))
            })
    }

    pub async fn find_by_key(
        &self,
        tenant_id: Uuid,
        provider_id: &str,
        idempotency_key: &str,
    ) -> FulfillmentResult<Option<provider_operation::Model>> {
        provider_operation::Entity::find()
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::ProviderId.eq(provider_id))
            .filter(provider_operation::Column::IdempotencyKey.eq(idempotency_key))
            .one(&self.db)
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn find_fulfillment_key(
        &self,
        tenant_id: Uuid,
        fulfillment_id: Uuid,
        key: &str,
    ) -> FulfillmentResult<Option<provider_operation::Model>> {
        validate_operation_identity(tenant_id, fulfillment_id)?;
        find_fulfillment_key_on_connection(&self.db, tenant_id, fulfillment_id, key).await
    }

    pub async fn claim_execution(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentResult<Option<provider_operation::Model>> {
        self.claim_execution_with_stock_scope(tenant_id, operation_id, None)
            .await
    }

    pub(crate) async fn claim_execution_with_stock_scope(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        scope: Option<&crate::ShipmentStockScope>,
    ) -> FulfillmentResult<Option<provider_operation::Model>> {
        validate_operation_identity(tenant_id, operation_id)?;
        // Serialize carrier admission on its Fulfillment, not only on a caller-selected key.
        // Unknown/succeeded-but-uncommitted legacy operations must not be bypassed by a new key.
        let current = self.get(tenant_id, operation_id).await?;
        let txn = self.db.begin().await?;
        if txn.get_database_backend() == sea_orm::DbBackend::Sqlite {
            // Acquire the writer fence before any transaction-local read. Competing deferred
            // read transactions must not race to upgrade after observing the same free claim.
            txn.execute_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "UPDATE fulfillment_provider_operations SET updated_at = updated_at WHERE 0"
                    .to_owned(),
            ))
            .await?;
        }
        let parent_query = crate::entities::fulfillment::Entity::find_by_id(current.fulfillment_id)
            .filter(crate::entities::fulfillment::Column::TenantId.eq(tenant_id));
        let parent_query = if txn.get_database_backend() == sea_orm::DbBackend::Sqlite {
            parent_query
        } else {
            parent_query.lock_exclusive()
        };
        let parent = parent_query
            .one(&txn)
            .await?
            .ok_or(FulfillmentError::FulfillmentNotFound(
                current.fulfillment_id,
            ))?;
        let identity = find_fulfillment_key_on_connection(
            &txn,
            tenant_id,
            parent.id,
            &current.idempotency_key,
        )
        .await?;
        if identity.as_ref().is_none_or(|row| row.id != operation_id) {
            txn.rollback().await?;
            return Err(provider_identity_ambiguous());
        }
        let unresolved = provider_operation::Entity::find()
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::FulfillmentId.eq(parent.id))
            .filter(provider_operation::Column::Id.ne(operation_id))
            .filter(unresolved_provider_effects())
            .limit(1)
            .one(&txn)
            .await?;
        if unresolved.is_some() {
            txn.rollback().await?;
            return Ok(None);
        }
        if let Some(scope) = scope {
            // INVARIANT: In-memory input validation that the prepared carrier scope belongs to this operation tenant and fulfillment.
            if scope.tenant_id != tenant_id || scope.fulfillment_id != parent.id {
                txn.rollback().await?;
                return Err(FulfillmentError::Validation(
                    "prepared carrier scope is not owned by this operation".into(),
                ));
            }
            crate::FulfillmentService::new(self.db.clone())
                .correlate_shipment_stock_scope(&txn, scope)
                .await?;
        }
        let update = provider_operation::Entity::update_many()
            .col_expr(
                provider_operation::Column::Status,
                Expr::value(PROVIDER_OPERATION_EXECUTING),
            )
            .col_expr(
                provider_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::Id.eq(operation_id))
            .filter(provider_operation::Column::ProviderResult.is_null())
            .filter(provider_operation::Column::ProviderReference.is_null())
            .filter(provider_operation::Column::ProviderCompletedAt.is_null())
            .filter(provider_operation::Column::CommittedAt.is_null())
            .filter(provider_operation::Column::Status.is_in([PROVIDER_OPERATION_PENDING]))
            .exec(&txn)
            .await?;

        if update.rows_affected == 0 {
            txn.rollback().await?;
            return Ok(None);
        }
        let claimed = provider_operation::Entity::find_by_id(operation_id)
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await?;
        txn.commit().await?;
        Ok(claimed)
    }

    /// Only the freshly claiming gateway may call this before it has invoked the provider.
    /// ERROR is not used: legacy error rows do not establish a known-not-invoked outcome.
    pub(crate) async fn release_uninvoked_claim(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentResult<()> {
        validate_operation_identity(tenant_id, operation_id)?;
        let update = provider_operation::Entity::update_many()
            .col_expr(
                provider_operation::Column::Status,
                Expr::value(PROVIDER_OPERATION_PENDING),
            )
            .col_expr(
                provider_operation::Column::ErrorMessage,
                Expr::value(Some(
                    "known_not_invoked:deadline_exhausted_before_provider".to_string(),
                )),
            )
            .col_expr(
                provider_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::Id.eq(operation_id))
            .filter(provider_operation::Column::Status.eq(PROVIDER_OPERATION_EXECUTING))
            .filter(provider_operation::Column::ProviderResult.is_null())
            .filter(provider_operation::Column::ProviderReference.is_null())
            .filter(provider_operation::Column::ProviderCompletedAt.is_null())
            .filter(provider_operation::Column::CommittedAt.is_null())
            .exec(&self.db)
            .await?;
        if update.rows_affected != 1 {
            return Err(FulfillmentError::OwnerPort(
                rustok_api::PortError::invariant_violation(
                    "fulfillment.provider_claim_release_unverified",
                    "known-not-invoked claim could not be released; reconcile original operation",
                ),
            ));
        }
        Ok(())
    }

    pub async fn mark_provider_succeeded(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        provider_reference: Option<String>,
        provider_result: Value,
    ) -> FulfillmentResult<provider_operation::Model> {
        validate_operation_identity(tenant_id, operation_id)?;
        validate_durable_provider_payload(&provider_result, "provider_result")?;
        let current = self.get(tenant_id, operation_id).await?;
        let provider_reference = preserve_provider_reference(
            &current,
            validate_provider_result_for_operation(&current, provider_reference, &provider_result)?,
        )?;
        if matches!(
            current.status.as_str(),
            PROVIDER_OPERATION_SUCCEEDED | PROVIDER_OPERATION_COMMITTED
        ) {
            require_matching_provider_outcome(&current, &provider_reference, &provider_result)?;
            return Ok(current);
        }
        if current.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED {
            return self
                .mark_execution_reconciliation_required(
                    tenant_id,
                    operation_id,
                    provider_reference,
                    Some(provider_result),
                    "late provider success retained after quarantine; reconcile local persistence",
                )
                .await;
        }
        if current.status != PROVIDER_OPERATION_EXECUTING {
            return Err(FulfillmentError::InvalidTransition {
                from: current.status,
                to: PROVIDER_OPERATION_SUCCEEDED.to_string(),
            });
        }
        let reference_match = observed_reference(&current);
        let now = Utc::now();
        let update = provider_operation::Entity::update_many()
            .col_expr(
                provider_operation::Column::Status,
                Expr::value(PROVIDER_OPERATION_SUCCEEDED),
            )
            .col_expr(
                provider_operation::Column::ProviderReference,
                Expr::value(provider_reference.clone()),
            )
            .col_expr(
                provider_operation::Column::ProviderResult,
                Expr::value(Some(provider_result.clone())),
            )
            .col_expr(
                provider_operation::Column::ErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(provider_operation::Column::UpdatedAt, Expr::value(now))
            .col_expr(
                provider_operation::Column::ProviderCompletedAt,
                Expr::value(Some(now)),
            )
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::Id.eq(operation_id))
            .filter(provider_operation::Column::Status.eq(PROVIDER_OPERATION_EXECUTING))
            .filter(provider_operation::Column::ProviderResult.is_null())
            .filter(provider_operation::Column::CommittedAt.is_null())
            .filter(reference_match)
            .exec(&self.db)
            .await;
        let update = match update {
            Ok(update) => update,
            Err(source) => {
                let fallback = self
                    .mark_execution_reconciliation_required(
                        tenant_id,
                        operation_id,
                        provider_reference,
                        Some(provider_result),
                        "provider succeeded, but persisting the success checkpoint failed",
                    )
                    .await;
                return match fallback {
                    Ok(model) => Ok(model),
                    Err(_) => {
                        tracing::error!(
                            operation_id_non_nil = !operation_id.is_nil(),
                            success_checkpoint_failed = true,
                            fallback_checkpoint_failed = true,
                            "fulfillment provider success checkpoint failed"
                        );
                        Err(FulfillmentError::Database(source))
                    }
                };
            }
        };
        if update.rows_affected == 0 {
            let current = self.get(tenant_id, operation_id).await?;
            if current.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED {
                // A stale-execution quarantine may win the CAS while the carrier succeeds.
                // Preserve the actual result, but do not silently promote its recovery state.
                return self.mark_execution_reconciliation_required(
                    tenant_id, operation_id, provider_reference, Some(provider_result),
                    "late provider success retained after quarantine; reconcile local persistence",
                ).await;
            }
            if matches!(
                current.status.as_str(),
                PROVIDER_OPERATION_SUCCEEDED | PROVIDER_OPERATION_COMMITTED
            ) {
                require_matching_provider_outcome(&current, &provider_reference, &provider_result)?;
                return Ok(current);
            }
            return Err(provider_outcome_conflict());
        }
        self.get(tenant_id, operation_id).await
    }

    pub async fn mark_provider_error(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        error_message: impl Into<String>,
    ) -> FulfillmentResult<provider_operation::Model> {
        validate_operation_identity(tenant_id, operation_id)?;
        let error_message = normalize_error(error_message.into());
        let current = self.get(tenant_id, operation_id).await?;
        if current.status == PROVIDER_OPERATION_EXECUTING {
            return self
                .mark_execution_reconciliation_required(
                    tenant_id,
                    operation_id,
                    None,
                    None,
                    error_message,
                )
                .await;
        }
        if current.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED
            || current.status == PROVIDER_OPERATION_ERROR
        {
            return Ok(current);
        }
        Err(FulfillmentError::InvalidTransition {
            from: current.status,
            to: PROVIDER_OPERATION_RECONCILIATION_REQUIRED.to_string(),
        })
    }

    /// Record an ambiguous provider outcome directly from an executing claim.
    ///
    /// This is used when the adapter returned an error after invocation, or when
    /// persisting a successful result failed. Such operations are never made
    /// retryable automatically because the external side effect may have happened.
    pub async fn mark_execution_reconciliation_required(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        provider_reference: Option<String>,
        provider_result: Option<Value>,
        error_message: impl Into<String>,
    ) -> FulfillmentResult<provider_operation::Model> {
        validate_operation_identity(tenant_id, operation_id)?;
        validate_optional_boundary_text("provider_reference", provider_reference.as_deref(), 191)?;
        let provider_reference = normalize_optional(provider_reference);
        let error_message = normalize_error(error_message.into());
        // At most one retry for the ordinary Executing -> quarantine race. This only
        // checkpoints evidence; it never invokes, requeues or authorizes a provider.
        for _ in 0..2 {
            let current = self.get(tenant_id, operation_id).await?;
            let reported = if let Some(result) = provider_result.as_ref() {
                validate_durable_provider_payload(result, "provider_result")?;
                validate_provider_result_for_operation(
                    &current,
                    provider_reference.clone(),
                    result,
                )?
            } else {
                provider_reference.clone()
            };
            let reference = preserve_provider_reference(&current, reported)?;
            if let (Some(saved), Some(reported)) = (&current.provider_result, &provider_result)
                && saved != reported
            {
                return Err(provider_outcome_conflict());
            }
            if !matches!(
                current.status.as_str(),
                PROVIDER_OPERATION_EXECUTING | PROVIDER_OPERATION_RECONCILIATION_REQUIRED
            ) {
                return Err(provider_outcome_conflict());
            }
            let new_evidence = (current.provider_result.is_none() && provider_result.is_some())
                || (current.provider_reference.is_none() && reference.is_some());
            if current.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED && !new_evidence {
                return Ok(current);
            }
            let reference_match = observed_reference(&current);
            let result_match = if current.provider_result.is_none() {
                provider_operation::Column::ProviderResult.is_null()
            } else {
                provider_operation::Column::ProviderResult.is_not_null()
            };
            let reference_value: sea_orm::sea_query::SimpleExpr =
                if current.provider_reference.is_some() {
                    Expr::col(provider_operation::Column::ProviderReference)
                } else {
                    Expr::value(reference)
                };
            let result_value: sea_orm::sea_query::SimpleExpr =
                if current.provider_result.is_some() || provider_result.is_none() {
                    Expr::col(provider_operation::Column::ProviderResult)
                } else {
                    Expr::value(provider_result.clone())
                };
            let completed: sea_orm::sea_query::SimpleExpr =
                if current.provider_completed_at.is_some() {
                    Expr::col(provider_operation::Column::ProviderCompletedAt)
                } else {
                    Expr::current_timestamp()
                };
            let update = provider_operation::Entity::update_many()
                .col_expr(
                    provider_operation::Column::Status,
                    Expr::value(PROVIDER_OPERATION_RECONCILIATION_REQUIRED),
                )
                .col_expr(
                    provider_operation::Column::ProviderReference,
                    reference_value,
                )
                .col_expr(provider_operation::Column::ProviderResult, result_value)
                .col_expr(
                    provider_operation::Column::ErrorMessage,
                    Expr::value(Some(error_message.clone())),
                )
                .col_expr(
                    provider_operation::Column::UpdatedAt,
                    Expr::current_timestamp(),
                )
                .col_expr(provider_operation::Column::ProviderCompletedAt, completed)
                .filter(provider_operation::Column::TenantId.eq(tenant_id))
                .filter(provider_operation::Column::Id.eq(operation_id))
                .filter(provider_operation::Column::Status.eq(current.status))
                .filter(provider_operation::Column::CommittedAt.is_null())
                .filter(reference_match)
                .filter(result_match)
                .exec(&self.db)
                .await?;
            if update.rows_affected == 1 {
                return self.get(tenant_id, operation_id).await;
            }
        }
        Err(provider_outcome_conflict())
    }

    pub async fn mark_reconciliation_required(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        error_message: impl Into<String>,
    ) -> FulfillmentResult<provider_operation::Model> {
        validate_operation_identity(tenant_id, operation_id)?;
        let current = self.get(tenant_id, operation_id).await?;
        if current.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED {
            return Ok(current);
        }
        ensure_transition(&current.status, PROVIDER_OPERATION_RECONCILIATION_REQUIRED)?;

        let provider_completed_at = if current.provider_completed_at.is_none() {
            Expr::value(Some(Utc::now()))
        } else {
            Expr::col(provider_operation::Column::ProviderCompletedAt)
        };
        let update = provider_operation::Entity::update_many()
            .col_expr(
                provider_operation::Column::Status,
                Expr::value(PROVIDER_OPERATION_RECONCILIATION_REQUIRED),
            )
            .col_expr(
                provider_operation::Column::ErrorMessage,
                Expr::value(Some(normalize_error(error_message.into()))),
            )
            .col_expr(
                provider_operation::Column::UpdatedAt,
                Expr::current_timestamp(),
            )
            .col_expr(
                provider_operation::Column::ProviderCompletedAt,
                provider_completed_at,
            )
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::Id.eq(operation_id))
            .filter(
                provider_operation::Column::Status
                    .is_in([PROVIDER_OPERATION_EXECUTING, PROVIDER_OPERATION_SUCCEEDED]),
            )
            .exec(&self.db)
            .await?;

        if update.rows_affected == 0 {
            let current = self.get(tenant_id, operation_id).await?;
            if current.status == PROVIDER_OPERATION_RECONCILIATION_REQUIRED {
                return Ok(current);
            }
            return Err(FulfillmentError::InvalidTransition {
                from: current.status,
                to: PROVIDER_OPERATION_RECONCILIATION_REQUIRED.to_string(),
            });
        }

        self.get(tenant_id, operation_id).await
    }

    pub(crate) async fn mark_committed_in_txn(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentResult<provider_operation::Model> {
        validate_operation_identity(tenant_id, operation_id)?;
        let current = provider_operation::Entity::find_by_id(operation_id)
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .one(txn)
            .await?
            .ok_or_else(|| {
                FulfillmentError::Validation(format!(
                    "provider operation {operation_id} was not found for tenant {tenant_id}"
                ))
            })?;

        if current.status == PROVIDER_OPERATION_COMMITTED {
            return Ok(current);
        }
        ensure_transition(&current.status, PROVIDER_OPERATION_COMMITTED)?;

        let now = Utc::now();
        let provider_completed_at: sea_orm::sea_query::SimpleExpr =
            if current.provider_completed_at.is_none() {
                Expr::value(Some(now))
            } else {
                Expr::col(provider_operation::Column::ProviderCompletedAt)
            };
        let update = provider_operation::Entity::update_many()
            .col_expr(
                provider_operation::Column::Status,
                Expr::value(PROVIDER_OPERATION_COMMITTED),
            )
            .col_expr(
                provider_operation::Column::ErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(provider_operation::Column::UpdatedAt, Expr::value(now))
            .col_expr(
                provider_operation::Column::ProviderCompletedAt,
                provider_completed_at,
            )
            .col_expr(
                provider_operation::Column::CommittedAt,
                Expr::value(Some(now)),
            )
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::Id.eq(operation_id))
            .filter(provider_operation::Column::Status.is_in([
                PROVIDER_OPERATION_SUCCEEDED,
                PROVIDER_OPERATION_RECONCILIATION_REQUIRED,
            ]))
            .exec(txn)
            .await?;

        if update.rows_affected == 0 {
            let current = provider_operation::Entity::find_by_id(operation_id)
                .filter(provider_operation::Column::TenantId.eq(tenant_id))
                .one(txn)
                .await?
                .ok_or_else(|| {
                    FulfillmentError::Validation(format!(
                        "provider operation {operation_id} was not found for tenant {tenant_id}"
                    ))
                })?;
            if current.status == PROVIDER_OPERATION_COMMITTED {
                return Ok(current);
            }
            return Err(FulfillmentError::InvalidTransition {
                from: current.status,
                to: PROVIDER_OPERATION_COMMITTED.to_string(),
            });
        }

        provider_operation::Entity::find_by_id(operation_id)
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .one(txn)
            .await?
            .ok_or_else(|| {
                FulfillmentError::Validation(format!(
                    "provider operation {operation_id} disappeared after commit"
                ))
            })
    }

    pub async fn mark_committed(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentResult<provider_operation::Model> {
        validate_operation_identity(tenant_id, operation_id)?;
        let current = self.get(tenant_id, operation_id).await?;
        if current.status == PROVIDER_OPERATION_COMMITTED {
            return Ok(current);
        }
        ensure_transition(&current.status, PROVIDER_OPERATION_COMMITTED)?;

        let now = Utc::now();
        let provider_completed_at = if current.provider_completed_at.is_none() {
            Expr::value(Some(now))
        } else {
            Expr::col(provider_operation::Column::ProviderCompletedAt)
        };
        let update = provider_operation::Entity::update_many()
            .col_expr(
                provider_operation::Column::Status,
                Expr::value(PROVIDER_OPERATION_COMMITTED),
            )
            .col_expr(
                provider_operation::Column::ErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(provider_operation::Column::UpdatedAt, Expr::value(now))
            .col_expr(
                provider_operation::Column::ProviderCompletedAt,
                provider_completed_at,
            )
            .col_expr(
                provider_operation::Column::CommittedAt,
                Expr::value(Some(now)),
            )
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::Id.eq(operation_id))
            .filter(provider_operation::Column::Status.is_in([
                PROVIDER_OPERATION_SUCCEEDED,
                PROVIDER_OPERATION_RECONCILIATION_REQUIRED,
            ]))
            .exec(&self.db)
            .await?;

        if update.rows_affected == 0 {
            let current = self.get(tenant_id, operation_id).await?;
            if current.status == PROVIDER_OPERATION_COMMITTED {
                return Ok(current);
            }
            return Err(FulfillmentError::InvalidTransition {
                from: current.status,
                to: PROVIDER_OPERATION_COMMITTED.to_string(),
            });
        }

        self.get(tenant_id, operation_id).await
    }

    pub async fn begin_snapshot(
        &self,
        input: BeginProviderOperation,
    ) -> FulfillmentResult<ProviderOperationSnapshot> {
        self.begin(input).await.map(Into::into)
    }

    pub async fn get_snapshot(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentResult<ProviderOperationSnapshot> {
        self.get(tenant_id, operation_id).await.map(Into::into)
    }

    pub async fn claim_execution_snapshot(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> FulfillmentResult<Option<ProviderOperationSnapshot>> {
        self.claim_execution(tenant_id, operation_id)
            .await
            .map(|row| row.map(Into::into))
    }

    pub async fn mark_provider_succeeded_snapshot(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        provider_reference: Option<String>,
        provider_result: Value,
    ) -> FulfillmentResult<ProviderOperationSnapshot> {
        self.mark_provider_succeeded(tenant_id, operation_id, provider_reference, provider_result)
            .await
            .map(Into::into)
    }

    pub async fn mark_execution_reconciliation_required_snapshot(
        &self,
        tenant_id: Uuid,
        operation_id: Uuid,
        provider_reference: Option<String>,
        provider_result: Option<Value>,
        error_message: impl Into<String>,
    ) -> FulfillmentResult<ProviderOperationSnapshot> {
        self.mark_execution_reconciliation_required(
            tenant_id,
            operation_id,
            provider_reference,
            provider_result,
            error_message,
        )
        .await
        .map(Into::into)
    }

    pub async fn list_pending_create_label_for_order(
        &self,
        tenant_id: Uuid,
        order_id: Uuid,
    ) -> FulfillmentResult<Vec<PendingCreateLabelOperation>> {
        validate_operation_identity(tenant_id, order_id)?;
        let fulfillments = crate::entities::fulfillment::Entity::find()
            .filter(crate::entities::fulfillment::Column::TenantId.eq(tenant_id))
            .filter(crate::entities::fulfillment::Column::OrderId.eq(order_id))
            .all(&self.db)
            .await?;
        if fulfillments.is_empty() {
            return Ok(Vec::new());
        }
        let fulfillment_ids = fulfillments.iter().map(|row| row.id).collect::<Vec<_>>();
        let operations = provider_operation::Entity::find()
            .filter(provider_operation::Column::TenantId.eq(tenant_id))
            .filter(provider_operation::Column::FulfillmentId.is_in(fulfillment_ids))
            .filter(provider_operation::Column::Operation.eq("create_label"))
            .filter(provider_operation::Column::Status.is_in([
                PROVIDER_OPERATION_PENDING.to_string(),
                PROVIDER_OPERATION_ERROR.to_string(),
            ]))
            .order_by_asc(provider_operation::Column::CreatedAt)
            .order_by_asc(provider_operation::Column::Id)
            .all(&self.db)
            .await?;
        Ok(operations
            .into_iter()
            .map(|operation| PendingCreateLabelOperation {
                id: operation.id,
                tenant_id: operation.tenant_id,
                fulfillment_id: operation.fulfillment_id,
                order_id,
                provider_id: operation.provider_id,
                status: operation.status,
                created_at: operation.created_at,
            })
            .collect())
    }

    pub async fn list_pending_create_label_operations(
        &self,
        after: Option<(DateTime<FixedOffset>, Uuid)>,
        limit: u64,
    ) -> FulfillmentResult<PendingCreateLabelOperationsPage> {
        let scan_limit = limit.clamp(1, 500);
        let mut query = provider_operation::Entity::find()
            .filter(provider_operation::Column::Operation.eq("create_label"))
            .filter(provider_operation::Column::Status.is_in([
                PROVIDER_OPERATION_PENDING.to_string(),
                PROVIDER_OPERATION_ERROR.to_string(),
            ]));
        if let Some((after_created_at, after_id)) = after {
            query = query.filter(
                Condition::any()
                    .add(provider_operation::Column::CreatedAt.gt(after_created_at))
                    .add(
                        Condition::all()
                            .add(provider_operation::Column::CreatedAt.eq(after_created_at))
                            .add(provider_operation::Column::Id.gt(after_id)),
                    ),
            );
        }
        let operations = query
            .order_by_asc(provider_operation::Column::CreatedAt)
            .order_by_asc(provider_operation::Column::Id)
            .limit(scan_limit)
            .all(&self.db)
            .await?;
        if operations.is_empty() {
            return Ok(PendingCreateLabelOperationsPage {
                entries: Vec::new(),
                next_cursor: None,
            });
        }
        let next_cursor = if (operations.len() as u64) == scan_limit {
            operations.last().map(|last| (last.created_at, last.id))
        } else {
            None
        };
        let fulfillment_ids = operations
            .iter()
            .map(|operation| operation.fulfillment_id)
            .collect::<Vec<_>>();
        let parents = crate::entities::fulfillment::Entity::find()
            .filter(crate::entities::fulfillment::Column::Id.is_in(fulfillment_ids))
            .all(&self.db)
            .await?;
        let parent_map: HashMap<(Uuid, Uuid), Uuid> = parents
            .into_iter()
            .map(|parent| ((parent.tenant_id, parent.id), parent.order_id))
            .collect();
        let mut entries = Vec::with_capacity(operations.len());
        for operation in operations {
            let Some(&order_id) = parent_map.get(&(operation.tenant_id, operation.fulfillment_id))
            else {
                entries.push(PendingCreateLabelSweepEntry::Orphan {
                    id: operation.id,
                    tenant_id: operation.tenant_id,
                    fulfillment_id: operation.fulfillment_id,
                });
                continue;
            };
            entries.push(PendingCreateLabelSweepEntry::Ready(
                PendingCreateLabelOperation {
                    id: operation.id,
                    tenant_id: operation.tenant_id,
                    fulfillment_id: operation.fulfillment_id,
                    order_id,
                    provider_id: operation.provider_id,
                    status: operation.status,
                    created_at: operation.created_at,
                },
            ));
        }
        Ok(PendingCreateLabelOperationsPage {
            entries,
            next_cursor,
        })
    }
}

fn provider_outcome_conflict() -> FulfillmentError {
    FulfillmentError::OwnerPort(rustok_api::PortError::invariant_violation(
        "fulfillment.provider_outcome_conflict",
        "retained provider outcome conflicts with the checkpoint; reconcile the original operation without overwriting evidence",
    ))
}

fn observed_reference(current: &provider_operation::Model) -> sea_orm::sea_query::SimpleExpr {
    match &current.provider_reference {
        Some(reference) => provider_operation::Column::ProviderReference.eq(reference.clone()),
        None => provider_operation::Column::ProviderReference.is_null(),
    }
}

fn preserve_provider_reference(
    current: &provider_operation::Model,
    reported: Option<String>,
) -> FulfillmentResult<Option<String>> {
    if let (Some(saved), Some(reported)) = (&current.provider_reference, &reported)
        && saved != reported
    {
        return Err(provider_outcome_conflict());
    }
    Ok(reported.or_else(|| current.provider_reference.clone()))
}

fn require_matching_provider_outcome(
    current: &provider_operation::Model,
    reference: &Option<String>,
    result: &Value,
) -> FulfillmentResult<()> {
    if current.provider_result.as_ref() != Some(result)
        || &current.provider_reference != reference
        || current.provider_completed_at.is_none()
        || (current.status == PROVIDER_OPERATION_COMMITTED && current.committed_at.is_none())
    {
        return Err(provider_outcome_conflict());
    }
    Ok(())
}

/// Read-only owner lookup: a mutable shipping option must not create another provider attempt
/// for an already bound caller intent. Never guess an oldest provider for historical collisions.
async fn find_fulfillment_key_on_connection<C: ConnectionTrait>(
    conn: &C,
    tenant_id: Uuid,
    fulfillment_id: Uuid,
    key: &str,
) -> FulfillmentResult<Option<provider_operation::Model>> {
    let mut rows = provider_operation::Entity::find()
        .filter(provider_operation::Column::TenantId.eq(tenant_id))
        .filter(provider_operation::Column::FulfillmentId.eq(fulfillment_id))
        .filter(provider_operation::Column::IdempotencyKey.eq(key))
        .limit(2)
        .all(conn)
        .await?;
    if rows.len() > 1 {
        return Err(provider_identity_ambiguous());
    }
    Ok(rows.pop())
}

fn provider_identity_ambiguous() -> FulfillmentError {
    FulfillmentError::OwnerPort(rustok_api::PortError::invariant_violation(
        "fulfillment.provider_operation_identity_ambiguous",
        "retained caller identity has conflicting provider bindings; reconcile original operations without choosing an oldest row or rotating keys",
    ))
}

pub(crate) fn validate_provider_result_for_operation(
    current: &provider_operation::Model,
    provider_reference: Option<String>,
    provider_result: &Value,
) -> FulfillmentResult<Option<String>> {
    let typed_result: FulfillmentProviderOperationResult =
        serde_json::from_value(provider_result.clone()).map_err(|error| {
            FulfillmentError::ProviderResultInvalid(format!(
                "provider_result does not match the fulfillment provider contract: {error}"
            ))
        })?;

    validate_provider_id(&typed_result.provider_id).map_err(provider_result_invalid)?;
    validate_optional_boundary_text(
        "external_reference",
        typed_result.external_reference.as_deref(),
        191,
    )
    .map_err(provider_result_invalid)?;
    validate_optional_boundary_text(
        "tracking_number",
        typed_result.tracking_number.as_deref(),
        FULFILLMENT_TRACKING_NUMBER_MAX_LEN,
    )
    .map_err(provider_result_invalid)?;

    if typed_result.provider_id != current.provider_id {
        return Err(FulfillmentError::ProviderResultInvalid(format!(
            "provider_result provider_id {} does not match journal provider {}",
            typed_result.provider_id, current.provider_id
        )));
    }

    if !typed_result.metadata.is_object() {
        return Err(FulfillmentError::ProviderResultInvalid(
            "provider_result metadata must be a JSON object".to_string(),
        ));
    }
    validate_provider_metadata_safety(&typed_result.metadata)?;
    validate_optional_boundary_text("provider_reference", provider_reference.as_deref(), 191)
        .map_err(provider_result_invalid)?;

    let result_reference = normalize_optional(typed_result.external_reference.clone());
    let supplied_reference = normalize_optional(provider_reference);
    if let (Some(supplied), Some(result)) = (&supplied_reference, &result_reference)
        && supplied != result
    {
        return Err(FulfillmentError::ProviderResultInvalid(
            "provider_reference does not match provider_result.external_reference".to_string(),
        ));
    }

    Ok(supplied_reference.or(result_reference))
}

fn provider_result_invalid(error: FulfillmentError) -> FulfillmentError {
    match error {
        FulfillmentError::Validation(message) => FulfillmentError::ProviderResultInvalid(message),
        other => other,
    }
}
pub(crate) fn validate_provider_operation_tenant(tenant_id: Uuid) -> FulfillmentResult<()> {
    if tenant_id.is_nil() {
        return Err(FulfillmentError::Validation(
            "tenant_id must not be nil".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_operation_identity(
    tenant_id: Uuid,
    operation_id: Uuid,
) -> FulfillmentResult<()> {
    if tenant_id.is_nil() || operation_id.is_nil() {
        return Err(FulfillmentError::Validation(
            "provider operation requires non-nil tenant_id and operation_id".to_string(),
        ));
    }
    Ok(())
}

fn normalize_begin_input(
    mut input: BeginProviderOperation,
) -> FulfillmentResult<BeginProviderOperation> {
    input.operation = input.operation.trim().to_ascii_lowercase();
    if !matches!(
        input.operation.as_str(),
        "create_label" | "ship" | "reship" | "cancel"
    ) {
        return Err(FulfillmentError::Validation(format!(
            "unsupported fulfillment provider operation `{}`",
            input.operation
        )));
    }

    input.provider_id = input.provider_id.trim().to_string();
    if input.tenant_id.is_nil() || input.fulfillment_id.is_nil() {
        return Err(FulfillmentError::Validation(
            "provider operation requires non-nil tenant_id and fulfillment_id".to_string(),
        ));
    }
    if input.provider_id.is_empty() || input.provider_id.len() > 100 {
        return Err(FulfillmentError::Validation(
            "provider_id must contain 1 to 100 characters".to_string(),
        ));
    }
    if input.idempotency_key.trim().is_empty() || input.idempotency_key.len() > 191 {
        return Err(FulfillmentError::Validation(
            "idempotency_key must contain 1 to 191 characters".to_string(),
        ));
    }
    if !input.request_payload.is_object() {
        return Err(FulfillmentError::Validation(
            "provider operation request_payload must be a JSON object".to_string(),
        ));
    }
    validate_durable_provider_payload(&input.request_payload, "request_payload")?;
    Ok(input)
}

fn ensure_same_request(
    existing: &provider_operation::Model,
    input: &BeginProviderOperation,
) -> FulfillmentResult<()> {
    if existing.fulfillment_id != input.fulfillment_id
        || existing.provider_id != input.provider_id
        || existing.operation != input.operation
        || existing.request_payload != input.request_payload
    {
        return Err(FulfillmentError::Validation(format!(
            "idempotency key `{}` is already bound to a different fulfillment provider request",
            input.idempotency_key
        )));
    }
    Ok(())
}

/// One owner predicate for carrier claims and local progress fences. A status alone cannot
/// hide retained outcome markers; malformed Pending/Committed and unknown historical states
/// require reconciliation, not a new identity. Valid committed work permits a later intent.
pub(super) fn unresolved_provider_effects() -> Condition {
    use provider_operation::Column;
    Condition::any()
        .add(Column::Status.is_not_in([PROVIDER_OPERATION_PENDING, PROVIDER_OPERATION_COMMITTED]))
        .add(
            Condition::all()
                .add(Column::Status.eq(PROVIDER_OPERATION_PENDING))
                .add(
                    Condition::any()
                        .add(Column::ProviderResult.is_not_null())
                        .add(Column::ProviderReference.is_not_null())
                        .add(Column::ProviderCompletedAt.is_not_null())
                        .add(Column::CommittedAt.is_not_null()),
                ),
        )
        .add(
            Condition::all()
                .add(Column::Status.eq(PROVIDER_OPERATION_COMMITTED))
                .add(
                    Condition::any()
                        .add(Column::ProviderResult.is_null())
                        .add(Column::ProviderCompletedAt.is_null())
                        .add(Column::CommittedAt.is_null()),
                ),
        )
}

fn ensure_transition(from: &str, to: &str) -> FulfillmentResult<()> {
    let allowed = match to {
        PROVIDER_OPERATION_EXECUTING => from == PROVIDER_OPERATION_PENDING,
        PROVIDER_OPERATION_SUCCEEDED => from == PROVIDER_OPERATION_EXECUTING,
        PROVIDER_OPERATION_ERROR => {
            matches!(
                from,
                PROVIDER_OPERATION_EXECUTING | PROVIDER_OPERATION_ERROR
            )
        }
        PROVIDER_OPERATION_RECONCILIATION_REQUIRED => {
            matches!(
                from,
                PROVIDER_OPERATION_EXECUTING | PROVIDER_OPERATION_SUCCEEDED
            )
        }
        PROVIDER_OPERATION_COMMITTED => matches!(
            from,
            PROVIDER_OPERATION_SUCCEEDED | PROVIDER_OPERATION_RECONCILIATION_REQUIRED
        ),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(FulfillmentError::InvalidTransition {
            from: from.to_string(),
            to: to.to_string(),
        })
    }
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn normalize_error(value: String) -> String {
    let value = value.trim();
    let value = if value.is_empty() {
        "provider operation failed"
    } else {
        value
    };
    if value.len() <= 2000 {
        value.to_string()
    } else {
        value.chars().take(2000).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::MAX_PROVIDER_OPERATION_PAYLOAD_BYTES;

    #[test]
    fn provider_operation_transition_matrix_is_fail_closed() {
        assert!(
            ensure_transition(PROVIDER_OPERATION_PENDING, PROVIDER_OPERATION_EXECUTING).is_ok()
        );
        assert!(ensure_transition(PROVIDER_OPERATION_ERROR, PROVIDER_OPERATION_EXECUTING).is_err());
        assert!(ensure_transition(PROVIDER_OPERATION_EXECUTING, PROVIDER_OPERATION_ERROR).is_ok());
        assert!(
            ensure_transition(PROVIDER_OPERATION_EXECUTING, PROVIDER_OPERATION_SUCCEEDED).is_ok()
        );
        assert!(
            ensure_transition(PROVIDER_OPERATION_SUCCEEDED, PROVIDER_OPERATION_COMMITTED).is_ok()
        );
        assert!(
            ensure_transition(
                PROVIDER_OPERATION_SUCCEEDED,
                PROVIDER_OPERATION_RECONCILIATION_REQUIRED
            )
            .is_ok()
        );
        assert!(
            ensure_transition(PROVIDER_OPERATION_PENDING, PROVIDER_OPERATION_SUCCEEDED).is_err()
        );
        assert!(
            ensure_transition(PROVIDER_OPERATION_PENDING, PROVIDER_OPERATION_COMMITTED).is_err()
        );
    }

    #[test]
    fn provider_operation_identity_rejects_nil_ids() {
        assert!(validate_provider_operation_tenant(Uuid::nil()).is_err());
        assert!(validate_operation_identity(Uuid::new_v4(), Uuid::nil()).is_err());
        assert!(validate_operation_identity(Uuid::nil(), Uuid::new_v4()).is_err());
        assert!(validate_operation_identity(Uuid::new_v4(), Uuid::new_v4()).is_ok());
    }

    #[test]
    fn provider_operation_input_requires_object_payload() {
        let error = normalize_begin_input(BeginProviderOperation {
            tenant_id: Uuid::new_v4(),
            fulfillment_id: Uuid::new_v4(),
            operation: "ship".to_string(),
            provider_id: "manual".to_string(),
            idempotency_key: "key".to_string(),
            request_payload: Value::Null,
        })
        .expect_err("non-object payload must be rejected");
        assert!(matches!(error, FulfillmentError::Validation(_)));
    }

    #[test]
    fn provider_operation_allows_executing_to_reconciliation() {
        assert!(
            ensure_transition(
                PROVIDER_OPERATION_EXECUTING,
                PROVIDER_OPERATION_RECONCILIATION_REQUIRED,
            )
            .is_ok()
        );
    }

    #[test]
    fn provider_operation_payloads_are_bounded() {
        let oversized =
            serde_json::json!({"metadata": "x".repeat(MAX_PROVIDER_OPERATION_PAYLOAD_BYTES)});
        assert!(validate_durable_provider_payload(&oversized, "provider_result").is_err());
    }

    #[test]
    fn provider_operation_payload_limit_accepts_small_json() {
        let payload = serde_json::json!({"provider": "carrier", "tracking_number": "track-1"});
        assert!(validate_durable_provider_payload(&payload, "provider_result").is_ok());
    }

    #[test]
    fn empty_provider_error_is_normalized_to_safe_default() {
        assert_eq!(
            normalize_error("   ".to_string()),
            "provider operation failed"
        );
    }

    #[tokio::test]
    async fn pending_create_label_page_preserves_order_of_ready_and_orphan_entries() {
        use chrono::Duration;
        use sea_orm::{ActiveModelTrait, Database, DbBackend, Schema, Set};

        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite memory db");
        let schema = Schema::new(DbBackend::Sqlite);
        db.execute(&schema.create_table_from_entity(crate::entities::fulfillment::Entity))
            .await
            .expect("create fulfillments table");
        db.execute(&schema.create_table_from_entity(provider_operation::Entity))
            .await
            .expect("create provider_operations table");

        let tenant_id = Uuid::new_v4();
        let order_id_1 = Uuid::new_v4();
        let order_id_2 = Uuid::new_v4();
        let fulfillment_1 = Uuid::new_v4();
        let fulfillment_2 = Uuid::new_v4();
        let orphan_fulfillment = Uuid::new_v4();
        let t0: DateTime<FixedOffset> = chrono::Utc::now().fixed_offset();
        let t1 = t0 + Duration::seconds(10);
        let t2 = t0 + Duration::seconds(20);

        for (fulfillment_id, order_id) in [(fulfillment_1, order_id_1), (fulfillment_2, order_id_2)]
        {
            crate::entities::fulfillment::ActiveModel {
                id: Set(fulfillment_id),
                tenant_id: Set(tenant_id),
                order_id: Set(order_id),
                shipping_option_id: Set(None),
                customer_id: Set(None),
                checkout_operation_id: Set(None),
                checkout_fulfillment_index: Set(None),
                checkout_plan_hash: Set(None),
                status: Set("pending".to_string()),
                carrier: Set(None),
                tracking_number: Set(None),
                delivered_note: Set(None),
                cancellation_reason: Set(None),
                metadata: Set(serde_json::json!({})),
                created_at: Set(t0),
                updated_at: Set(t0),
                shipped_at: Set(None),
                delivered_at: Set(None),
                cancelled_at: Set(None),
            }
            .insert(&db)
            .await
            .expect("insert fulfillment");
        }

        let op_1 = Uuid::new_v4();
        let op_orphan = Uuid::new_v4();
        let op_2 = Uuid::new_v4();

        for (id, fulfillment_id, key, created_at) in [
            (op_1, fulfillment_1, "k1", t0),
            (op_orphan, orphan_fulfillment, "k2", t1),
            (op_2, fulfillment_2, "k3", t2),
        ] {
            provider_operation::ActiveModel {
                id: Set(id),
                tenant_id: Set(tenant_id),
                fulfillment_id: Set(fulfillment_id),
                operation: Set("create_label".to_string()),
                provider_id: Set("manual".to_string()),
                idempotency_key: Set(key.to_string()),
                status: Set(PROVIDER_OPERATION_PENDING.to_string()),
                request_payload: Set(serde_json::json!({})),
                provider_reference: Set(None),
                provider_result: Set(None),
                error_message: Set(None),
                created_at: Set(created_at),
                updated_at: Set(created_at),
                provider_completed_at: Set(None),
                committed_at: Set(None),
            }
            .insert(&db)
            .await
            .expect("insert provider operation");
        }

        let journal = FulfillmentProviderOperationJournal::new(db);
        let page1 = journal
            .list_pending_create_label_operations(None, 2)
            .await
            .expect("page1");
        assert_eq!(page1.entries.len(), 2);
        assert!(matches!(
            &page1.entries[0],
            PendingCreateLabelSweepEntry::Ready(op) if op.id == op_1 && op.order_id == order_id_1
        ));
        assert!(matches!(
            &page1.entries[1],
            PendingCreateLabelSweepEntry::Orphan { id, fulfillment_id, .. }
                if *id == op_orphan && *fulfillment_id == orphan_fulfillment
        ));
        assert_eq!(page1.next_cursor, Some((t1, op_orphan)));

        let page2 = journal
            .list_pending_create_label_operations(page1.next_cursor, 2)
            .await
            .expect("page2");
        assert_eq!(page2.entries.len(), 1);
        assert!(matches!(
            &page2.entries[0],
            PendingCreateLabelSweepEntry::Ready(op) if op.id == op_2 && op.order_id == order_id_2
        ));
        assert_eq!(page2.next_cursor, None);
    }
}
