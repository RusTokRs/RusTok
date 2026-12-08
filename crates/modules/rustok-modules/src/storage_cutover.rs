//! Owner-only authority for the first, database-side CAS cutover boundary.
//! Neither this state nor a zero outstanding count proves external quiescence.
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait};
use uuid::Uuid;

use crate::backend::{SupportedBackend, begin_fenced_transaction, set_platform_scope};
use crate::{ControlPlaneInfrastructure, ModuleInstallationError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactStorageCutoverPhase {
    Legacy,
    Draining,
    DatabaseDrained,
}

/// Current owner facts. Counts include expired but still persisted admissions.
/// This is an observation, not an external drain certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactStorageCutoverStatus {
    pub phase: ArtifactStorageCutoverPhase,
    pub revision: u64,
    pub drain_id: Option<Uuid>,
    pub drain_started_at: Option<DateTime<Utc>>,
    pub database_drained_at: Option<DateTime<Utc>>,
    pub publication_reservations: u64,
    pub deleting_gc_candidates: u64,
    pub active_node_claims: u64,
}

impl ArtifactStorageCutoverStatus {
    pub fn has_outstanding_admissions(&self) -> bool {
        self.publication_reservations != 0
            || self.deleting_gc_candidates != 0
            || self.active_node_claims != 0
    }
}

/// Trusted platform-maintenance composition, not a tenant/browser command.
/// Starting a drain is irreversible. Do not invoke on a serving fleet
/// without the coordinated maintenance procedure.
#[derive(Clone)]
pub struct ArtifactStorageCutoverService {
    db: DatabaseConnection,
    infrastructure: ControlPlaneInfrastructure,
}

fn store_error(error: impl std::fmt::Display) -> ModuleInstallationError {
    ModuleInstallationError::Store(error.to_string())
}

fn conflict(message: impl Into<String>) -> ModuleInstallationError {
    ModuleInstallationError::AdmissionRevisionConflict(message.into())
}

const DRAINED_PREDICATE: &str =
    "NOT EXISTS (SELECT 1 FROM module_artifact_blob_publication_reservations)
     AND NOT EXISTS (SELECT 1 FROM module_artifact_blob_gc_candidates WHERE state='deleting')
     AND NOT EXISTS (SELECT 1 FROM module_artifact_node_reconciliation_assignments
                     WHERE active_claim_id IS NOT NULL)";

async fn ensure_complete_visibility(
    db: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<(), ModuleInstallationError> {
    if backend == SupportedBackend::Postgres {
        let row = db.query_one_raw(Statement::from_string(
            backend.db_backend(),
            "SELECT row_security_active('module_artifact_storage_cutover'::regclass)
                 OR row_security_active('module_artifact_blob_publication_reservations'::regclass)
                 OR row_security_active('module_artifact_blob_gc_candidates'::regclass)
                 OR row_security_active('module_artifact_node_reconciliation_assignments'::regclass)
                 AS incomplete",
        )).await.map_err(store_error)?.ok_or_else(|| store_error("CAS cutover visibility check returned no row"))?;
        if row.try_get::<bool>("", "incomplete").map_err(store_error)? {
            return Err(store_error("CAS cutover requires complete platform visibility"));
        }
    }
    Ok(())
}

async fn read_status(
    db: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<ArtifactStorageCutoverStatus, ModuleInstallationError> {
    let row = db.query_one_raw(Statement::from_string(
        backend.db_backend(),
        "SELECT phase,revision,drain_id,drain_started_at,database_drained_at,
          (SELECT COUNT(*) FROM module_artifact_blob_publication_reservations) AS publication_reservations,
          (SELECT COUNT(*) FROM module_artifact_blob_gc_candidates WHERE state='deleting') AS deleting_gc_candidates,
          (SELECT COUNT(*) FROM module_artifact_node_reconciliation_assignments
           WHERE active_claim_id IS NOT NULL) AS active_node_claims
         FROM module_artifact_storage_cutover WHERE state_id='current'",
    )).await.map_err(store_error)?.ok_or_else(|| store_error("CAS cutover authority is missing"))?;
    let phase: String = row.try_get("", "phase").map_err(store_error)?;
    let revision: i64 = row.try_get("", "revision").map_err(store_error)?;
    let phase = match (phase.as_str(), revision) {
        ("legacy", 0) => ArtifactStorageCutoverPhase::Legacy,
        ("draining", 1) => ArtifactStorageCutoverPhase::Draining,
        ("database_drained", 2) => ArtifactStorageCutoverPhase::DatabaseDrained,
        _ => return Err(store_error("invalid CAS cutover phase/revision")),
    };
    let count = |column| -> Result<u64, ModuleInstallationError> {
        let value: i64 = row.try_get("", column).map_err(store_error)?;
        u64::try_from(value).map_err(store_error)
    };
    let status = ArtifactStorageCutoverStatus {
        phase,
        revision: u64::try_from(revision).map_err(store_error)?,
        drain_id: backend.optional_uuid_from_row(&row, "drain_id").map_err(store_error)?,
        drain_started_at: backend.optional_datetime_from_row(&row, "drain_started_at").map_err(store_error)?,
        database_drained_at: backend.optional_datetime_from_row(&row, "database_drained_at").map_err(store_error)?,
        publication_reservations: count("publication_reservations")?,
        deleting_gc_candidates: count("deleting_gc_candidates")?,
        active_node_claims: count("active_node_claims")?,
    };
    let has_drain = status.drain_id.is_some_and(|id| !id.is_nil())
        && status.drain_started_at.is_some();
    let valid = match status.phase {
        ArtifactStorageCutoverPhase::Legacy => status.drain_id.is_none()
            && status.drain_started_at.is_none() && status.database_drained_at.is_none(),
        ArtifactStorageCutoverPhase::Draining => has_drain && status.database_drained_at.is_none(),
        ArtifactStorageCutoverPhase::DatabaseDrained => has_drain
            && matches!((status.drain_started_at, status.database_drained_at),
                (Some(start), Some(end)) if end >= start)
            && !status.has_outstanding_admissions(),
    };
    if !valid {
        return Err(store_error("CAS cutover state contradicts its durable evidence"));
    }
    Ok(status)
}

impl ArtifactStorageCutoverService {
    pub(crate) fn new(db: DatabaseConnection, infrastructure: ControlPlaneInfrastructure) -> Self {
        Self { db, infrastructure }
    }

    async fn transaction(&self) -> Result<(DatabaseTransaction, SupportedBackend), ModuleInstallationError> {
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let transaction = begin_fenced_transaction(&self.db).await.map_err(store_error)?;
        set_platform_scope(&transaction).await.map_err(store_error)?;
        ensure_complete_visibility(&transaction, backend).await?;
        Ok((transaction, backend))
    }

    pub async fn status(&self) -> Result<ArtifactStorageCutoverStatus, ModuleInstallationError> {
        let (transaction, backend) = self.transaction().await?;
        let status = read_status(&transaction, backend).await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(status)
    }

    /// The caller supplies one stable non-nil operation UUID. Exact replay
    /// returns current status for that drain; a different UUID cannot replace
    /// it. No storage effect or process shutdown is performed by this command.
    pub async fn begin_drain(
        &self,
        drain_id: Uuid,
    ) -> Result<ArtifactStorageCutoverStatus, ModuleInstallationError> {
        if drain_id.is_nil() {
            return Err(conflict("CAS cutover requires a non-nil drain identity"));
        }
        let (transaction, backend) = self.transaction().await?;
        let updated = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_storage_cutover
                 SET phase='draining',revision=1,drain_id={},drain_started_at={}
                 WHERE state_id='current' AND phase='legacy' AND revision=0",
                backend.placeholder(1), backend.placeholder(2),
            ),
            vec![backend.uuid_value(drain_id), backend.datetime_value(self.infrastructure.now())],
        )).await.map_err(store_error)?;
        if updated.rows_affected() > 1 {
            return Err(store_error("CAS cutover has multiple authority rows"));
        }
        let status = read_status(&transaction, backend).await?;
        if status.drain_id != Some(drain_id) || status.phase == ArtifactStorageCutoverPhase::Legacy {
            return Err(conflict("CAS cutover drain identity conflicts with the permanent authority"));
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(status)
    }

    /// Settle the SQL admission boundary only. An expired reservation or
    /// assignment and a stalled GC claim are still counted; do not clear them
    /// here or infer external worker/provider quiescence from their absence.
    pub async fn confirm_database_drained(
        &self,
        drain_id: Uuid,
    ) -> Result<ArtifactStorageCutoverStatus, ModuleInstallationError> {
        if drain_id.is_nil() {
            return Err(conflict("CAS cutover requires a non-nil drain identity"));
        }
        let (transaction, backend) = self.transaction().await?;
        let updated = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_storage_cutover
                 SET phase='database_drained',revision=2,database_drained_at={}
                 WHERE state_id='current' AND phase='draining' AND revision=1
                   AND drain_id={} AND {DRAINED_PREDICATE}",
                backend.placeholder(1), backend.placeholder(2),
            ),
            vec![backend.datetime_value(self.infrastructure.now()), backend.uuid_value(drain_id)],
        )).await.map_err(store_error)?;
        if updated.rows_affected() > 1 {
            return Err(store_error("CAS cutover has multiple authority rows"));
        }
        let status = read_status(&transaction, backend).await?;
        if status.drain_id != Some(drain_id) {
            return Err(conflict("CAS cutover drain identity conflicts with the permanent authority"));
        }
        if status.phase != ArtifactStorageCutoverPhase::DatabaseDrained {
            return Err(conflict(format!(
                "CAS database drain is not settled: {} publication reservations, {} deleting GC claims, {} active node claims",
                status.publication_reservations, status.deleting_gc_candidates, status.active_node_claims,
            )));
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(status)
    }
}
