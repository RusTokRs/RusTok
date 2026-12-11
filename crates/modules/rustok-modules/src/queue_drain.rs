//! Bounded item-specific drain authorization for predecessor-incompatible queued work.
//!
//! Provides explicit, auditable draining (cancellation) of pending event and schedule
//! deliveries for an installation undergoing predecessor-incompatible migration,
//! decommissioning, or emergency shutdown without creating synthetic work or network traffic.

use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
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

pub struct ArtifactQueueDrainService {
    db: DatabaseConnection,
}

impl ArtifactQueueDrainService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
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

        let limit = request.limit.clamp(1, 500);
        let transaction = self.db.begin().await.map_err(storage_error)?;
        configure_tenant_scope(&transaction, request.tenant_id)
            .await
            .map_err(storage_error)?;

        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;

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
