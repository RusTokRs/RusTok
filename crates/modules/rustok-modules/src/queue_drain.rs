//! Bounded item-specific drain authorization for predecessor-incompatible queued work.
//!
//! Provides explicit, auditable draining (cancellation) of pending event and schedule
//! deliveries for an installation undergoing predecessor-incompatible migration,
//! decommissioning, or emergency shutdown without creating synthetic work or network traffic.

use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::SupportedBackend;
use crate::{ModuleCommandContext, data::configure_tenant_scope};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ArtifactQueueDrainError {
    #[error("Command context tenant does not match request tenant")]
    TenantMismatch,
    #[error("Drain reason must not be empty")]
    EmptyReason,
    #[error("Drain request is invalid or outside the supported batch bounds")]
    InvalidRequest,
    #[error("Queue-drain authorization denied")]
    AuthorizationDenied,
    #[error("Installation is unavailable in the requested tenant")]
    InstallationUnavailable,
    #[error("Queue-drain idempotency key was reused for a different command")]
    IdempotencyConflict,
    #[error("Storage error: {0}")]
    Storage(String),
}

fn storage_error<E: std::fmt::Display>(e: E) -> ArtifactQueueDrainError {
    ArtifactQueueDrainError::Storage(e.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactQueueDrainRequest {
    pub tenant_id: Uuid,
    pub installation_id: Uuid,
    pub limit: u32,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactQueueDrainReceipt {
    pub tenant_id: Uuid,
    pub installation_id: Uuid,
    pub drained_events: u64,
    pub drained_schedules: u64,
    pub remaining_pending: u64,
}

/// Host-supplied authorization. The host must hold its live principal and
/// operation authority through commit, including exact replays.
#[async_trait]
pub trait ArtifactQueueDrainAuthorizer: Send + Sync {
    async fn authorize_drain_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactQueueDrainRequest,
    ) -> Result<(), ArtifactQueueDrainError>;
    async fn ensure_authority_at_commit(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactQueueDrainRequest,
    ) -> Result<(), ArtifactQueueDrainError>;
}

pub struct ArtifactQueueDrainService<A> {
    db: DatabaseConnection,
    authorizer: A,
}

impl<A: ArtifactQueueDrainAuthorizer> ArtifactQueueDrainService<A> {
    pub fn new(db: DatabaseConnection, authorizer: A) -> Self {
        Self { db, authorizer }
    }

    /// Drains a bounded number of pending event and schedule deliveries for the given installation.
    ///
    /// Marked deliveries are terminated with `predecessor_incompatible_drain` and timestamped
    /// without dispatching any handler or generating external traffic. The limit
    /// applies independently to each queue. The remaining count is a snapshot
    /// of pending work, not a proof of quiescence or permission to retire an
    /// installation.
    pub async fn drain_incompatible_work(
        &self,
        request: ArtifactQueueDrainRequest,
    ) -> Result<ArtifactQueueDrainReceipt, ArtifactQueueDrainError> {
        if request.context.tenant_id != Some(request.tenant_id) {
            return Err(ArtifactQueueDrainError::TenantMismatch);
        }
        if request.reason.trim().is_empty() {
            return Err(ArtifactQueueDrainError::EmptyReason);
        }

        if request.tenant_id.is_nil()
            || request.installation_id.is_nil()
            || request.context.validate().is_err()
            || !(1..=500).contains(&request.limit)
            || request.reason.len() > 2000
            || request.reason.chars().any(char::is_control)
        {
            return Err(ArtifactQueueDrainError::InvalidRequest);
        }
        let limit = request.limit;
        let digest =
            crate::idempotency::semantic_request_digest(&request).map_err(storage_error)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, request.tenant_id)
            .await
            .map_err(storage_error)?;

        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;

        self.authorizer
            .authorize_drain_on(&transaction, &request)
            .await?;
        let installation = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(), format!(
                "SELECT 1 AS present FROM module_artifact_installations WHERE installation_id={}
                 AND ((scope_kind='tenant' AND tenant_id={}) OR (scope_kind='platform' AND tenant_id IS NULL))",
                backend.placeholder(1), backend.placeholder(2),
            ),
            [backend.uuid_value(request.installation_id), backend.uuid_value(request.tenant_id)],
        )).await.map_err(storage_error)?;
        if installation.is_none() {
            return Err(ArtifactQueueDrainError::InstallationUnavailable);
        }
        // Reserve the command before either queue is touched. An exact
        // retry returns its original bounded receipt, never drains a new page.
        let inserted = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_queue_drain_receipts
                 (tenant_id,idempotency_key,installation_id,actor_id,correlation_id,trace_id,reason,request_digest,batch_limit,created_at)
                 VALUES ({},{},{},{},{},{},{},{},{},{})
                 ON CONFLICT (tenant_id,idempotency_key) DO NOTHING",
                backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),backend.placeholder(4),
                backend.placeholder(5),backend.placeholder(6),backend.placeholder(7),backend.placeholder(8),
                backend.placeholder(9),backend.now_sql(),
            ),
            vec![backend.uuid_value(request.tenant_id),backend.uuid_value(request.context.idempotency_key),
                 backend.uuid_value(request.installation_id),backend.uuid_value(request.context.actor_id),
                 backend.uuid_value(request.context.correlation_id),request.context.trace_id.clone().into(),
                 request.reason.clone().into(),digest.clone().into(),i32::try_from(limit).map_err(storage_error)?.into()],
        )).await.map_err(storage_error)?;
        if inserted.rows_affected() != 1 {
            let receipt = load_drain_receipt(&transaction, backend, &request, &digest).await?;
            self.authorizer
                .ensure_authority_at_commit(&transaction, &request)
                .await?;
            transaction.commit().await.map_err(storage_error)?;
            return Ok(receipt);
        }

        // Lock candidates before changing them, using the same nonblocking
        // row admission as the PostgreSQL delivery claim paths. The outer
        // predicate also fences the actual write against a changed status.
        let lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE SKIP LOCKED"
        } else {
            ""
        };

        // 1. Drain pending event deliveries
        let drained_events_result = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_event_deliveries \
                     SET status = 'dead_letter', dead_lettered_at = {}, \
                         last_error_code = 'predecessor_incompatible_drain', \
                         claimed_by = NULL, claimed_until = NULL \
                     WHERE tenant_id = {} AND installation_id = {} AND status = 'pending' \
                     AND delivery_id IN ( \
                         SELECT delivery_id FROM module_artifact_event_deliveries \
                         WHERE tenant_id = {} AND installation_id = {} AND status = 'pending' \
                         ORDER BY available_at, delivery_id LIMIT {}{lock} \
                     )",
                    backend.now_sql(),
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(1),
                    backend.placeholder(2),
                    limit,
                ),
                vec![
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.installation_id),
                ],
            ))
            .await
            .map_err(storage_error)?;
        let drained_events = drained_events_result.rows_affected();

        // 2. Drain pending schedule deliveries
        let drained_schedules_result = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_schedule_deliveries \
                     SET status = 'cancelled', cancelled_at = {}, \
                         last_error_code = 'predecessor_incompatible_drain', \
                         claimed_by = NULL, claimed_until = NULL \
                     WHERE tenant_id = {} AND installation_id = {} AND status = 'pending' \
                     AND delivery_id IN ( \
                         SELECT delivery_id FROM module_artifact_schedule_deliveries \
                         WHERE tenant_id = {} AND installation_id = {} AND status = 'pending' \
                         ORDER BY available_at, delivery_id LIMIT {}{lock} \
                     )",
                    backend.now_sql(),
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(1),
                    backend.placeholder(2),
                    limit,
                ),
                vec![
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.installation_id),
                ],
            ))
            .await
            .map_err(storage_error)?;
        let drained_schedules = drained_schedules_result.rows_affected();

        // Read both counts in one statement so PostgreSQL READ COMMITTED
        // does not combine snapshots taken at different times.
        let remaining_row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT \
                     (SELECT COUNT(*) FROM module_artifact_event_deliveries \
                      WHERE tenant_id = {} AND installation_id = {} AND status = 'pending') AS events, \
                     (SELECT COUNT(*) FROM module_artifact_schedule_deliveries \
                      WHERE tenant_id = {} AND installation_id = {} AND status = 'pending') AS schedules",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.installation_id),
                ],
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| storage_error("remaining delivery count query returned no row"))?;
        let remaining_events: i64 = remaining_row.try_get("", "events").map_err(storage_error)?;
        let remaining_schedules: i64 = remaining_row
            .try_get("", "schedules")
            .map_err(storage_error)?;
        let remaining_pending = u64::try_from(remaining_events)
            .map_err(storage_error)?
            .checked_add(u64::try_from(remaining_schedules).map_err(storage_error)?)
            .ok_or_else(|| storage_error("remaining delivery count overflow"))?;

        let completed = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(), format!(
                "UPDATE module_artifact_queue_drain_receipts SET drained_events={}, drained_schedules={}, remaining_pending={}, completed_at={}
                 WHERE tenant_id={} AND idempotency_key={} AND completed_at IS NULL",
                backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),backend.now_sql(),backend.placeholder(4),backend.placeholder(5),
            ), vec![
                i64::try_from(drained_events).map_err(storage_error)?.into(),
                i64::try_from(drained_schedules).map_err(storage_error)?.into(),
                i64::try_from(remaining_pending).map_err(storage_error)?.into(),
                backend.uuid_value(request.tenant_id),backend.uuid_value(request.context.idempotency_key)
            ],
        )).await.map_err(storage_error)?;
        if completed.rows_affected() != 1 {
            return Err(storage_error(
                "queue-drain receipt completion did not persist",
            ));
        }
        self.authorizer
            .ensure_authority_at_commit(&transaction, &request)
            .await?;
        transaction.commit().await.map_err(storage_error)?;

        Ok(ArtifactQueueDrainReceipt {
            tenant_id: request.tenant_id,
            installation_id: request.installation_id,
            drained_events,
            drained_schedules,
            remaining_pending,
        })
    }
}

async fn load_drain_receipt(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactQueueDrainRequest,
    digest: &str,
) -> Result<ArtifactQueueDrainReceipt, ArtifactQueueDrainError> {
    let row = transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT installation_id,actor_id,request_digest,batch_limit,drained_events,drained_schedules,remaining_pending,(completed_at IS NOT NULL) AS completed
             FROM module_artifact_queue_drain_receipts WHERE tenant_id={} AND idempotency_key={}",
            backend.placeholder(1),backend.placeholder(2),
        ),
        [backend.uuid_value(request.tenant_id), backend.uuid_value(request.context.idempotency_key)],
    )).await.map_err(storage_error)?.ok_or_else(|| storage_error("queue-drain reservation disappeared"))?;
    if backend
        .uuid_from_row(&row, "installation_id")
        .map_err(storage_error)?
        != request.installation_id
        || backend
            .uuid_from_row(&row, "actor_id")
            .map_err(storage_error)?
            != request.context.actor_id
        || row
            .try_get::<String>("", "request_digest")
            .map_err(storage_error)?
            != digest
        || u32::try_from(
            row.try_get::<i32>("", "batch_limit")
                .map_err(storage_error)?,
        )
        .map_err(storage_error)?
            != request.limit
    {
        return Err(ArtifactQueueDrainError::IdempotencyConflict);
    }
    if !backend
        .bool_from_row(&row, "completed")
        .map_err(storage_error)?
    {
        return Err(storage_error("queue-drain receipt is incomplete"));
    }
    let count = |column: &str| -> Result<u64, ArtifactQueueDrainError> {
        u64::try_from(row.try_get::<i64>("", column).map_err(storage_error)?).map_err(storage_error)
    };
    let receipt = ArtifactQueueDrainReceipt {
        tenant_id: request.tenant_id,
        installation_id: request.installation_id,
        drained_events: count("drained_events")?,
        drained_schedules: count("drained_schedules")?,
        remaining_pending: count("remaining_pending")?,
    };
    if receipt.drained_events > u64::from(request.limit)
        || receipt.drained_schedules > u64::from(request.limit)
    {
        return Err(storage_error(
            "queue-drain receipt exceeds the admitted batch bounds",
        ));
    }
    Ok(receipt)
}
