//! Owner-only authority for the first, database-side CAS cutover boundary.
//! Neither this state nor a zero outstanding count proves external quiescence.
mod aws_sts;
mod credential_broker;
mod credential_issuance;
mod principal_evidence;
mod principal_history;
pub(crate) mod principal_purpose;
mod principal_registry;
pub use aws_sts::{
    AwsStsBootstrapCredentials, AwsStsCli, AwsStsGenerationCredential, AwsStsGenerationPlan,
    AwsStsRestoreVersionIssuer,
};
pub use credential_broker::{
    StorageCredentialDispatchOutcome, StorageCredentialDispatchRecord, StorageCredentialProvider,
    StorageCredentialProviderError,
};
pub use credential_issuance::{
    StorageCredentialIssuance, StorageCredentialIssuanceReceipt, StorageCredentialIssuanceRecord,
    StorageCredentialSettlement, StorageCredentialSettlementReceipt,
};
pub use principal_evidence::{
    AwsStoragePrincipalEvidence, AwsStoragePrincipalEvidenceKind,
    AwsStoragePrincipalEvidenceVerifier,
};
pub use principal_history::{
    AwsStoragePrincipalChange, AwsStoragePrincipalChangeAction,
    AwsStoragePrincipalChangeAuthorizer, AwsStoragePrincipalHistory,
    AwsStoragePrincipalHistoryAuthorizer, AwsStoragePrincipalHistoryEntry,
    AwsStoragePrincipalHistoryPurpose,
};
pub use principal_registry::{
    StoragePrincipalPurpose, StoragePrincipalRecord, StoragePrincipalRegistration,
    StoragePrincipalRegistrationReceipt, StoragePrincipalRetirement,
    StoragePrincipalRetirementReceipt,
};

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use std::sync::{Arc, OnceLock};
use tokio::sync::{OnceCell, OwnedRwLockReadGuard, RwLock};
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
    pub unresolved_legacy_effects: u64,
    /// A separate worker shutdown gate; not part of SQL admission drain.
    pub registered_legacy_workers: u64,
    pub unacknowledged_legacy_workers: u64,
    /// A declared external fencing plan, not a provider acknowledgement.
    pub credential_fence_plan_id: Option<Uuid>,
    /// An offline attestation exists; independent live verification is still required.
    pub credential_fence_attested: bool,
}

impl ArtifactStorageCutoverStatus {
    pub fn has_outstanding_admissions(&self) -> bool {
        self.publication_reservations != 0
            || self.deleting_gc_candidates != 0
            || self.active_node_claims != 0
            || self.unresolved_legacy_effects != 0
    }
}

/// One registration per owner composition, shared by every clone and adapter.
/// Never load or adopt a newer epoch into an already constructed legacy writer.
#[derive(Clone, Default)]
pub(crate) struct LegacyWorkerRegistration {
    instance_id: Arc<OnceLock<Uuid>>,
    identity: Arc<OnceCell<LegacyWorkerIdentity>>,
    // Shared local gate: an outstanding permit owns a read guard until drop.
    // An exclusive guard permanently closes this composition on acknowledgement.
    admission: Arc<RwLock<bool>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LegacyWorkerIdentity {
    id: Uuid,
    admission_revision: i64,
}

const LEGACY_WORKER_REVISION: i64 = 0;

/// Trusted platform-maintenance composition, not a tenant/browser command.
/// Starting a drain is irreversible. Do not invoke on a serving fleet
/// without the coordinated maintenance procedure.
#[derive(Clone)]
pub struct ArtifactStorageCutoverService {
    db: DatabaseConnection,
    infrastructure: ControlPlaneInfrastructure,
    worker: LegacyWorkerRegistration,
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
                     WHERE active_claim_id IS NOT NULL)
     AND NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_effects WHERE returned_at IS NULL AND NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations r WHERE r.effect_id=module_artifact_legacy_cas_effects.effect_id))";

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
                 OR row_security_active('module_artifact_legacy_cas_effects'::regclass)
                 OR row_security_active('module_artifact_legacy_cas_workers'::regclass)
                 OR row_security_active('module_artifact_legacy_cas_reconciliations'::regclass)
                 OR row_security_active('module_artifact_legacy_cas_worker_shutdowns'::regclass)
                 OR row_security_active('module_artifact_legacy_cas_credential_fence_plans'::regclass)
                 OR row_security_active('module_artifact_legacy_cas_credential_fence_receipts'::regclass)
                 AS incomplete",
        )).await.map_err(store_error)?.ok_or_else(|| store_error("CAS cutover visibility check returned no row"))?;
        if row.try_get::<bool>("", "incomplete").map_err(store_error)? {
            return Err(store_error(
                "CAS cutover requires complete platform visibility",
            ));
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
           WHERE active_claim_id IS NOT NULL) AS active_node_claims,
          (SELECT COUNT(*) FROM module_artifact_legacy_cas_effects
           WHERE returned_at IS NULL AND NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations r WHERE r.effect_id=module_artifact_legacy_cas_effects.effect_id)) AS unresolved_legacy_effects,
          (SELECT COUNT(*) FROM module_artifact_legacy_cas_workers) AS registered_legacy_workers,
          (SELECT COUNT(*) FROM module_artifact_legacy_cas_workers w
           WHERE NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_worker_shutdowns s
              WHERE s.worker_instance_id=w.worker_instance_id)) AS unacknowledged_legacy_workers,
          (SELECT plan_id FROM module_artifact_legacy_cas_credential_fence_plans
           WHERE drain_id=module_artifact_storage_cutover.drain_id) AS credential_fence_plan_id,
          EXISTS (SELECT 1 FROM module_artifact_legacy_cas_credential_fence_receipts
                  WHERE drain_id=module_artifact_storage_cutover.drain_id) AS credential_fence_attested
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
        drain_id: backend
            .optional_uuid_from_row(&row, "drain_id")
            .map_err(store_error)?,
        drain_started_at: backend
            .optional_datetime_from_row(&row, "drain_started_at")
            .map_err(store_error)?,
        database_drained_at: backend
            .optional_datetime_from_row(&row, "database_drained_at")
            .map_err(store_error)?,
        publication_reservations: count("publication_reservations")?,
        deleting_gc_candidates: count("deleting_gc_candidates")?,
        active_node_claims: count("active_node_claims")?,
        unresolved_legacy_effects: count("unresolved_legacy_effects")?,
        registered_legacy_workers: count("registered_legacy_workers")?,
        unacknowledged_legacy_workers: count("unacknowledged_legacy_workers")?,
        credential_fence_plan_id: backend
            .optional_uuid_from_row(&row, "credential_fence_plan_id")
            .map_err(store_error)?,
        credential_fence_attested: row
            .try_get("", "credential_fence_attested")
            .map_err(store_error)?,
    };
    let has_drain =
        status.drain_id.is_some_and(|id| !id.is_nil()) && status.drain_started_at.is_some();
    let valid = match status.phase {
        ArtifactStorageCutoverPhase::Legacy => {
            status.drain_id.is_none()
                && status.drain_started_at.is_none()
                && status.database_drained_at.is_none()
        }
        ArtifactStorageCutoverPhase::Draining => has_drain && status.database_drained_at.is_none(),
        ArtifactStorageCutoverPhase::DatabaseDrained => {
            has_drain
                && matches!((status.drain_started_at, status.database_drained_at),
                (Some(start), Some(end)) if end >= start)
                && !status.has_outstanding_admissions()
        }
    };
    if !valid
        || (status.credential_fence_attested && status.credential_fence_plan_id.is_none())
        || (status.phase == ArtifactStorageCutoverPhase::Legacy
            && status.credential_fence_plan_id.is_some())
    {
        return Err(store_error(
            "CAS cutover state contradicts its durable evidence",
        ));
    }
    Ok(status)
}

impl ArtifactStorageCutoverService {
    pub(crate) fn new(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
        worker: LegacyWorkerRegistration,
    ) -> Self {
        Self {
            db,
            infrastructure,
            worker,
        }
    }

    async fn transaction(
        &self,
    ) -> Result<(DatabaseTransaction, SupportedBackend), ModuleInstallationError> {
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let transaction = begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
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
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_storage_cutover
                 SET phase='draining',revision=1,drain_id={},drain_started_at={}
                 WHERE state_id='current' AND phase='legacy' AND revision=0",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(drain_id),
                    backend.datetime_value(self.infrastructure.now()),
                ],
            ))
            .await
            .map_err(store_error)?;
        if updated.rows_affected() > 1 {
            return Err(store_error("CAS cutover has multiple authority rows"));
        }
        let status = read_status(&transaction, backend).await?;
        if status.drain_id != Some(drain_id) || status.phase == ArtifactStorageCutoverPhase::Legacy
        {
            return Err(conflict(
                "CAS cutover drain identity conflicts with the permanent authority",
            ));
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
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_storage_cutover
                 SET phase='database_drained',revision=2,database_drained_at={}
                 WHERE state_id='current' AND phase='draining' AND revision=1
                   AND drain_id={} AND {DRAINED_PREDICATE}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.datetime_value(self.infrastructure.now()),
                    backend.uuid_value(drain_id),
                ],
            ))
            .await
            .map_err(store_error)?;
        if updated.rows_affected() > 1 {
            return Err(store_error("CAS cutover has multiple authority rows"));
        }
        let status = read_status(&transaction, backend).await?;
        if status.drain_id != Some(drain_id) {
            return Err(conflict(
                "CAS cutover drain identity conflicts with the permanent authority",
            ));
        }
        if status.phase != ArtifactStorageCutoverPhase::DatabaseDrained {
            return Err(conflict(format!(
                "CAS database drain is not settled: {} publication reservations, {} deleting GC claims, {} active node claims, {} unresolved legacy effects",
                status.publication_reservations,
                status.deleting_gc_candidates,
                status.active_node_claims,
                status.unresolved_legacy_effects,
            )));
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(status)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyCasEffectKind {
    Put,
    Delete,
}

impl LegacyCasEffectKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Put => "put",
            Self::Delete => "delete",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum LegacyCasEffectOutcome {
    Success,
    AlreadyExists,
    Precondition,
    NotFound,
}

impl LegacyCasEffectOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::AlreadyExists => "already_exists",
            Self::Precondition => "precondition",
            Self::NotFound => "not_found",
        }
    }
}

/// A non-replayable dispatch permit, minted only after SQL commits.
/// Dropping it deliberately does not settle the effect.
pub(crate) struct LegacyCasEffect {
    id: Uuid,
    kind: LegacyCasEffectKind,
    digest: String,
    key: String,
    started_at: DateTime<Utc>,
    worker: LegacyWorkerIdentity,
    _in_flight: OwnedRwLockReadGuard<bool>,
}

impl ArtifactStorageCutoverService {
    async fn legacy_worker_identity(
        &self,
    ) -> Result<LegacyWorkerIdentity, ModuleInstallationError> {
        let identity = self
            .worker
            .identity
            .get_or_try_init(|| async {
                // Keep the candidate UUID even after a failed or ambiguous commit.
                // A duplicate registration is not permission to adopt that row.
                let id = *self
                    .worker
                    .instance_id
                    .get_or_init(|| self.infrastructure.new_id());
                if id.is_nil() {
                    return Err(conflict("nil legacy CAS worker identity"));
                }
                let (transaction, backend) = self.transaction().await?;
                let inserted = transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!(
                            "INSERT INTO module_artifact_legacy_cas_workers
                     (worker_instance_id,admission_revision,registered_at) VALUES ({},{},{})",
                            backend.placeholder(1),
                            backend.placeholder(2),
                            backend.placeholder(3),
                        ),
                        vec![
                            backend.uuid_value(id),
                            LEGACY_WORKER_REVISION.into(),
                            backend.datetime_value(self.infrastructure.now()),
                        ],
                    ))
                    .await
                    .map_err(store_error)?;
                if inserted.rows_affected() != 1 {
                    return Err(store_error("legacy CAS worker was not registered"));
                }
                transaction.commit().await.map_err(store_error)?;
                Ok(LegacyWorkerIdentity {
                    id,
                    admission_revision: LEGACY_WORKER_REVISION,
                })
            })
            .await?;
        Ok(*identity)
    }

    pub(crate) async fn admit_legacy_effect(
        &self,
        kind: LegacyCasEffectKind,
        digest: &str,
        key: &str,
    ) -> Result<LegacyCasEffect, ModuleInstallationError> {
        if !crate::installation::valid_digest(digest) {
            return Err(conflict("invalid legacy CAS effect digest"));
        }
        let expected = format!(
            "module-artifact/objects/platform/sha256/{}/{}/{}",
            &digest[7..9],
            &digest[9..11],
            &digest[7..]
        );
        if key != expected {
            return Err(conflict("invalid legacy CAS effect physical key"));
        }
        let in_flight = self
            .worker
            .admission
            .clone()
            .try_read_owned()
            .map_err(|_| conflict("legacy CAS worker shutdown is in progress"))?;
        if *in_flight {
            return Err(conflict(
                "legacy CAS worker admission is permanently closed",
            ));
        }
        let worker = self.legacy_worker_identity().await?;
        let id = self.infrastructure.new_id();
        if id.is_nil() {
            return Err(conflict("nil legacy CAS effect identity"));
        }
        let started_at = self.infrastructure.now();
        let (transaction, backend) = self.transaction().await?;
        let inserted = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_legacy_cas_effects
                 (effect_id,kind,digest,storage_key,admission_revision,started_at,worker_instance_id,returned_at,outcome)
                 VALUES ({},{},{},{},{},{},{},NULL,NULL)",
                backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
                backend.placeholder(7),
            ),
            vec![backend.uuid_value(id), kind.as_str().into(), digest.into(),
                 key.into(), worker.admission_revision.into(), backend.datetime_value(started_at),
                 backend.uuid_value(worker.id)],
        )).await.map_err(store_error)?;
        if inserted.rows_affected() != 1 {
            return Err(store_error("legacy CAS effect was not admitted"));
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(LegacyCasEffect {
            id,
            kind,
            digest: digest.to_owned(),
            key: key.to_owned(),
            started_at,
            worker,
            _in_flight: in_flight,
        })
    }

    /// The caller observed a terminal provider response. This is not a
    /// receipt for a verified payload or for whole-fleet quiescence.
    pub(crate) async fn record_legacy_effect_returned(
        &self,
        effect: LegacyCasEffect,
        outcome: LegacyCasEffectOutcome,
    ) -> Result<(), ModuleInstallationError> {
        if self.worker.identity.get() != Some(&effect.worker) {
            return Err(conflict(
                "legacy CAS effect belongs to a different worker instance",
            ));
        }
        let (transaction, backend) = self.transaction().await?;
        let updated = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_legacy_cas_effects SET returned_at={},outcome={}
                 WHERE effect_id={} AND kind={} AND digest={} AND storage_key={}
                   AND admission_revision={} AND started_at={} AND worker_instance_id={} AND returned_at IS NULL",
                backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
                backend.placeholder(7), backend.placeholder(8), backend.placeholder(9),
            ),
            vec![backend.datetime_value(self.infrastructure.now()), outcome.as_str().into(),
                 backend.uuid_value(effect.id), effect.kind.as_str().into(), effect.digest.into(),
                 effect.key.into(), effect.worker.admission_revision.into(),
                 backend.datetime_value(effect.started_at), backend.uuid_value(effect.worker.id)],
        )).await.map_err(store_error)?;
        if updated.rows_affected() != 1 {
            return Err(store_error("legacy CAS effect settlement identity changed"));
        }
        transaction.commit().await.map_err(store_error)
    }
}

/// Immutable identity of a registered published-key attempt. Historical
/// attempts have no worker UUID; absence is evidence, not a wildcard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCasEffectIdentity {
    pub effect_id: Uuid,
    pub kind: LegacyCasEffectKind,
    pub digest: String,
    pub storage_key: String,
    pub worker_instance_id: Option<Uuid>,
    pub admission_revision: u64,
    pub started_at: DateTime<Utc>,
}

/// A trusted maintenance authority's assertion about the exact attempt.
/// Neither a timeout nor a HEAD/read/retry can establish these facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyCasReconciliationDisposition {
    NeverDispatched,
    TerminalNoFurtherEffects,
}

impl LegacyCasReconciliationDisposition {
    fn as_str(self) -> &'static str {
        match self {
            Self::NeverDispatched => "never_dispatched",
            Self::TerminalNoFurtherEffects => "terminal_no_further_effects",
        }
    }
}

/// The trusted offline authority must retain the evidence package, identified
/// by its UUID and SHA-256, covering this exact attempt, drain, inability to
/// dispatch in the future, and absence of pending provider-side effects.
/// This command records an attestation; it does not authenticate the package,
/// stop a worker, revoke credentials, or query the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCasReconciliation {
    pub effect: LegacyCasEffectIdentity,
    pub drain_id: Uuid,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
    pub disposition: LegacyCasReconciliationDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCasReconciliationReceipt {
    pub attestation: LegacyCasReconciliation,
    pub recorded_at: DateTime<Utc>,
}

async fn load_effect_identity(
    db: &DatabaseTransaction,
    backend: SupportedBackend,
    effect_id: Uuid,
    lock: bool,
) -> Result<Option<(LegacyCasEffectIdentity, bool)>, ModuleInstallationError> {
    let suffix = if lock && backend == SupportedBackend::Postgres {
        " FOR UPDATE NOWAIT"
    } else {
        ""
    };
    let row = db.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT effect_id,kind,digest,storage_key,worker_instance_id,admission_revision,started_at,
                 returned_at IS NOT NULL AS returned FROM module_artifact_legacy_cas_effects
                 WHERE effect_id={}{suffix}", backend.placeholder(1)),
        vec![backend.uuid_value(effect_id)],
    )).await.map_err(store_error)?;
    row.map(|row| {
        let returned = row.try_get("", "returned").map_err(store_error)?;
        Ok((decode_effect_identity(backend, &row)?, returned))
    })
    .transpose()
}

fn decode_effect_identity(
    backend: SupportedBackend,
    row: &sea_orm::QueryResult,
) -> Result<LegacyCasEffectIdentity, ModuleInstallationError> {
    let kind: String = row.try_get("", "kind").map_err(store_error)?;
    let kind = match kind.as_str() {
        "put" => LegacyCasEffectKind::Put,
        "delete" => LegacyCasEffectKind::Delete,
        _ => return Err(store_error("invalid legacy CAS effect kind")),
    };
    let revision: i64 = row.try_get("", "admission_revision").map_err(store_error)?;
    Ok(LegacyCasEffectIdentity {
        effect_id: backend
            .uuid_from_row(row, "effect_id")
            .map_err(store_error)?,
        kind,
        digest: row.try_get("", "digest").map_err(store_error)?,
        storage_key: row.try_get("", "storage_key").map_err(store_error)?,
        worker_instance_id: backend
            .optional_uuid_from_row(row, "worker_instance_id")
            .map_err(store_error)?,
        admission_revision: u64::try_from(revision).map_err(store_error)?,
        started_at: backend
            .datetime_from_row(row, "started_at")
            .map_err(store_error)?,
    })
}

impl ArtifactStorageCutoverService {
    /// Trusted maintenance lookup; no tenant or browser transport.
    pub async fn legacy_effect_identity(
        &self,
        effect_id: Uuid,
    ) -> Result<Option<LegacyCasEffectIdentity>, ModuleInstallationError> {
        let (transaction, backend) = self.transaction().await?;
        let identity = load_effect_identity(&transaction, backend, effect_id, false)
            .await?
            .map(|(identity, _)| identity);
        transaction.commit().await.map_err(store_error)?;
        Ok(identity)
    }

    /// Bounded live keyset inventory for trusted maintenance; repeat from the
    /// start if new legacy admissions are still possible. No status is changed.
    pub async fn unresolved_legacy_effects_after(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<LegacyCasEffectIdentity>, ModuleInstallationError> {
        if limit == 0 || limit > 1000 {
            return Err(conflict(
                "legacy CAS reconciliation page limit must be 1..=1000",
            ));
        }
        let (transaction, backend) = self.transaction().await?;
        let rows = transaction.query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT effect_id,kind,digest,storage_key,worker_instance_id,admission_revision,started_at
                     FROM module_artifact_legacy_cas_effects
                     WHERE returned_at IS NULL
                     AND NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_reconciliations r
                         WHERE r.effect_id=module_artifact_legacy_cas_effects.effect_id)
                     AND effect_id>{} ORDER BY effect_id LIMIT {}",
                     backend.placeholder(1), backend.placeholder(2)),
            vec![backend.uuid_value(after.unwrap_or_else(Uuid::nil)), i64::from(limit).into()],
        )).await.map_err(store_error)?;
        let identities = rows
            .iter()
            .map(|row| decode_effect_identity(backend, row))
            .collect::<Result<Vec<_>, _>>()?;
        transaction.commit().await.map_err(store_error)?;
        Ok(identities)
    }

    /// Record one explicit, externally established reconciliation during the
    /// exact drain. The caller is the trusted maintenance authority, NOT a
    /// worker or arbitrary tenant. The authority must independently prove that
    /// the original dispatch cannot start or produce any further effect.
    /// A replay of the exact evidence returns the original receipt.
    pub async fn reconcile_legacy_effect(
        &self,
        attestation: LegacyCasReconciliation,
    ) -> Result<LegacyCasReconciliationReceipt, ModuleInstallationError> {
        if attestation.effect.effect_id.is_nil()
            || attestation.drain_id.is_nil()
            || attestation.evidence_id.is_nil()
            || attestation.attestor_id.is_nil()
            || !crate::installation::valid_digest(&attestation.evidence_digest)
        {
            return Err(conflict(
                "invalid legacy CAS reconciliation evidence identity",
            ));
        }
        let (transaction, backend) = self.transaction().await?;
        // Canonical lock order: cutover row, then the original effect row.
        // On SQLite a stale snapshot cannot upgrade to a successful write.
        let suffix = if backend == SupportedBackend::Postgres {
            " FOR SHARE NOWAIT"
        } else {
            ""
        };
        let authority = transaction.query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT phase,revision,drain_id FROM module_artifact_storage_cutover WHERE state_id='current'{suffix}"),
        )).await.map_err(store_error)?.ok_or_else(|| store_error("CAS cutover authority is missing"))?;
        let (identity, returned) =
            load_effect_identity(&transaction, backend, attestation.effect.effect_id, true)
                .await?
                .ok_or_else(|| conflict("legacy CAS effect does not exist"))?;
        if identity != attestation.effect || returned {
            return Err(conflict(
                "legacy CAS reconciliation requires the exact unreturned effect",
            ));
        }
        let existing = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT drain_id,evidence_id,evidence_digest,attestor_id,disposition,recorded_at
                     FROM module_artifact_legacy_cas_reconciliations WHERE effect_id={}", backend.placeholder(1)),
            vec![backend.uuid_value(identity.effect_id)],
        )).await.map_err(store_error)?;
        let recorded_at = if let Some(row) = existing {
            if backend
                .uuid_from_row(&row, "drain_id")
                .map_err(store_error)?
                != attestation.drain_id
                || backend
                    .uuid_from_row(&row, "evidence_id")
                    .map_err(store_error)?
                    != attestation.evidence_id
                || row
                    .try_get::<String>("", "evidence_digest")
                    .map_err(store_error)?
                    != attestation.evidence_digest
                || backend
                    .uuid_from_row(&row, "attestor_id")
                    .map_err(store_error)?
                    != attestation.attestor_id
                || row
                    .try_get::<String>("", "disposition")
                    .map_err(store_error)?
                    != attestation.disposition.as_str()
            {
                return Err(conflict(
                    "legacy CAS reconciliation evidence conflicts with permanent receipt",
                ));
            }
            backend
                .datetime_from_row(&row, "recorded_at")
                .map_err(store_error)?
        } else {
            if authority
                .try_get::<String>("", "phase")
                .map_err(store_error)?
                != "draining"
                || authority
                    .try_get::<i64>("", "revision")
                    .map_err(store_error)?
                    != 1
                || backend
                    .optional_uuid_from_row(&authority, "drain_id")
                    .map_err(store_error)?
                    != Some(attestation.drain_id)
            {
                return Err(conflict(
                    "legacy CAS reconciliation requires the current drain",
                ));
            }
            let recorded_at = self.infrastructure.now();
            let revision = i64::try_from(identity.admission_revision).map_err(store_error)?;
            let inserted = transaction.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("INSERT INTO module_artifact_legacy_cas_reconciliations
                         (effect_id,worker_instance_id,admission_revision,drain_id,evidence_id,evidence_digest,attestor_id,disposition,recorded_at)
                         VALUES ({},{},{},{},{},{},{},{},{})",
                         backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                         backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
                         backend.placeholder(7), backend.placeholder(8), backend.placeholder(9)),
                vec![backend.uuid_value(identity.effect_id), backend.optional_uuid_value(identity.worker_instance_id),
                     revision.into(), backend.uuid_value(attestation.drain_id), backend.uuid_value(attestation.evidence_id),
                     attestation.evidence_digest.clone().into(), backend.uuid_value(attestation.attestor_id),
                     attestation.disposition.as_str().into(), backend.datetime_value(recorded_at)],
            )).await.map_err(store_error)?;
            if inserted.rows_affected() != 1 {
                return Err(store_error("legacy CAS reconciliation was not recorded"));
            }
            recorded_at
        };
        transaction.commit().await.map_err(store_error)?;
        Ok(LegacyCasReconciliationReceipt {
            attestation,
            recorded_at,
        })
    }
}

/// Durable acknowledgement of one owner-composition's local CAS shutdown.
/// This is not a process-exit, credential-revocation or provider certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyWorkerShutdownReceipt {
    pub worker_instance_id: Uuid,
    pub admission_revision: u64,
    pub drain_id: Uuid,
    pub acknowledged_at: DateTime<Utc>,
    pub source: LegacyWorkerShutdownSource,
}

/// Local admission closure and externally established process termination
/// are distinct evidence sources. External evidence is retained and verified
/// by the trusted offline maintenance authority, not by this receipt API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyWorkerShutdownSource {
    LocalComposition,
    ExternalAttestation {
        evidence_id: Uuid,
        evidence_digest: String,
        attestor_id: Uuid,
    },
}

/// A registered writer without a durable shutdown acknowledgement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnacknowledgedLegacyWorker {
    pub worker_instance_id: Uuid,
    pub admission_revision: u64,
    pub registered_at: DateTime<Utc>,
}

/// Trusted offline evidence for an exact registered worker instance that
/// can no longer issue any published-key dispatch. The caller must establish
/// the process/instance identity and irreversible cessation independently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyWorkerShutdownAttestation {
    pub worker: UnacknowledgedLegacyWorker,
    pub drain_id: Uuid,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
}

async fn persist_worker_shutdown(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    worker_instance_id: Uuid,
    admission_revision: i64,
    drain_id: Uuid,
    source: LegacyWorkerShutdownSource,
    now: DateTime<Utc>,
) -> Result<LegacyWorkerShutdownReceipt, ModuleInstallationError> {
    let (source_name, evidence_id, evidence_digest, attestor_id) = match &source {
        LegacyWorkerShutdownSource::LocalComposition => ("local_composition", None, None, None),
        LegacyWorkerShutdownSource::ExternalAttestation {
            evidence_id,
            evidence_digest,
            attestor_id,
        } => (
            "external_attestation",
            Some(*evidence_id),
            Some(evidence_digest.clone()),
            Some(*attestor_id),
        ),
    };
    // Both acknowledgement sources serialize on the same permanent worker row.
    let suffix = if backend == SupportedBackend::Postgres {
        " FOR UPDATE NOWAIT"
    } else {
        ""
    };
    transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT worker_instance_id FROM module_artifact_legacy_cas_workers
                 WHERE worker_instance_id={} AND admission_revision={}{suffix}",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                backend.uuid_value(worker_instance_id),
                admission_revision.into(),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| conflict("legacy worker registration is missing"))?;
    let existing = transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT admission_revision,drain_id,acknowledged_at,source,evidence_id,evidence_digest,attestor_id
                 FROM module_artifact_legacy_cas_worker_shutdowns WHERE worker_instance_id={}", backend.placeholder(1)),
        vec![backend.uuid_value(worker_instance_id)],
    )).await.map_err(store_error)?;
    let acknowledged_at = if let Some(row) = existing {
        if row
            .try_get::<i64>("", "admission_revision")
            .map_err(store_error)?
            != admission_revision
            || backend
                .uuid_from_row(&row, "drain_id")
                .map_err(store_error)?
                != drain_id
            || row.try_get::<String>("", "source").map_err(store_error)? != source_name
            || backend
                .optional_uuid_from_row(&row, "evidence_id")
                .map_err(store_error)?
                != evidence_id
            || row
                .try_get::<Option<String>>("", "evidence_digest")
                .map_err(store_error)?
                != evidence_digest
            || backend
                .optional_uuid_from_row(&row, "attestor_id")
                .map_err(store_error)?
                != attestor_id
        {
            return Err(conflict(
                "legacy worker shutdown conflicts with permanent acknowledgement",
            ));
        }
        backend
            .datetime_from_row(&row, "acknowledged_at")
            .map_err(store_error)?
    } else {
        let inserted = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO module_artifact_legacy_cas_worker_shutdowns
                     (worker_instance_id,admission_revision,drain_id,acknowledged_at,source,evidence_id,evidence_digest,attestor_id)
                     VALUES ({},{},{},{},{},{},{},{})",
                     backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4),
                     backend.placeholder(5), backend.placeholder(6), backend.placeholder(7), backend.placeholder(8)),
            vec![backend.uuid_value(worker_instance_id), admission_revision.into(), backend.uuid_value(drain_id),
                 backend.datetime_value(now), source_name.into(), backend.optional_uuid_value(evidence_id),
                 evidence_digest.into(), backend.optional_uuid_value(attestor_id)],
        )).await.map_err(store_error)?;
        if inserted.rows_affected() != 1 {
            return Err(store_error("legacy worker shutdown was not acknowledged"));
        }
        now
    };
    Ok(LegacyWorkerShutdownReceipt {
        worker_instance_id,
        admission_revision: u64::try_from(admission_revision).map_err(store_error)?,
        drain_id,
        acknowledged_at,
        source,
    })
}

impl ArtifactStorageCutoverService {
    /// Enumerate registered writers that still lack an acknowledgement.
    /// The inventory is live and not a complete fleet/process census.
    pub async fn unacknowledged_legacy_workers_after(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<UnacknowledgedLegacyWorker>, ModuleInstallationError> {
        if limit == 0 || limit > 1000 {
            return Err(conflict(
                "legacy worker shutdown page limit must be 1..=1000",
            ));
        }
        let (transaction, backend) = self.transaction().await?;
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT w.worker_instance_id,w.admission_revision,w.registered_at
                     FROM module_artifact_legacy_cas_workers w
                     WHERE w.worker_instance_id>{}
                     AND NOT EXISTS (SELECT 1 FROM module_artifact_legacy_cas_worker_shutdowns s
                         WHERE s.worker_instance_id=w.worker_instance_id)
                     ORDER BY w.worker_instance_id LIMIT {}",
                    backend.placeholder(1),
                    backend.placeholder(2)
                ),
                vec![
                    backend.uuid_value(after.unwrap_or_else(Uuid::nil)),
                    i64::from(limit).into(),
                ],
            ))
            .await
            .map_err(store_error)?;
        let workers = rows
            .iter()
            .map(|row| {
                let revision: i64 = row.try_get("", "admission_revision").map_err(store_error)?;
                Ok(UnacknowledgedLegacyWorker {
                    worker_instance_id: backend
                        .uuid_from_row(row, "worker_instance_id")
                        .map_err(store_error)?,
                    admission_revision: u64::try_from(revision).map_err(store_error)?,
                    registered_at: backend
                        .datetime_from_row(row, "registered_at")
                        .map_err(store_error)?,
                })
            })
            .collect::<Result<Vec<_>, ModuleInstallationError>>()?;
        transaction.commit().await.map_err(store_error)?;
        Ok(workers)
    }

    /// Called by the original owner composition after it stops issuing work.
    /// A normal shutdown in legacy phase does not create cutover evidence.
    pub async fn acknowledge_legacy_worker_shutdown_if_draining(
        &self,
    ) -> Result<Option<LegacyWorkerShutdownReceipt>, ModuleInstallationError> {
        self.close_legacy_worker(None).await
    }

    /// Close this composition irrevocably for published legacy CAS writes,
    /// then acknowledge its exact registered identity and drain. No other
    /// composition can use this API to attest for an absent/crashed writer.
    /// A live dispatch permit prevents acknowledgement even if SQL has a
    /// reconciliation receipt. Dropped/cancelled permits still need durable
    /// terminal or external reconciliation evidence.
    pub async fn acknowledge_legacy_worker_shutdown(
        &self,
        drain_id: Uuid,
    ) -> Result<Option<LegacyWorkerShutdownReceipt>, ModuleInstallationError> {
        if drain_id.is_nil() {
            return Err(conflict(
                "legacy worker shutdown requires a non-nil drain identity",
            ));
        }
        self.close_legacy_worker(Some(drain_id)).await
    }

    async fn close_legacy_worker(
        &self,
        expected_drain_id: Option<Uuid>,
    ) -> Result<Option<LegacyWorkerShutdownReceipt>, ModuleInstallationError> {
        let mut closed = self
            .worker
            .admission
            .try_write()
            .map_err(|_| conflict("legacy worker still holds an in-flight dispatch permit"))?;
        // A host shutdown closes the adapter even outside cutover or when
        // the database is unavailable. It never creates speculative evidence.
        if expected_drain_id.is_none() {
            *closed = true;
            if self.worker.instance_id.get().is_none() {
                return Ok(None);
            }
        }
        let (transaction, backend) = self.transaction().await?;
        let suffix = if backend == SupportedBackend::Postgres {
            " FOR SHARE NOWAIT"
        } else {
            ""
        };
        let authority = transaction.query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT phase,revision,drain_id FROM module_artifact_storage_cutover WHERE state_id='current'{suffix}"),
        )).await.map_err(store_error)?.ok_or_else(|| store_error("CAS cutover authority is missing"))?;
        let phase: String = authority.try_get("", "phase").map_err(store_error)?;
        let revision: i64 = authority.try_get("", "revision").map_err(store_error)?;
        let actual_drain_id = backend
            .optional_uuid_from_row(&authority, "drain_id")
            .map_err(store_error)?;
        if expected_drain_id.is_none()
            && phase == "legacy"
            && revision == 0
            && actual_drain_id.is_none()
        {
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        }
        let drain_id = actual_drain_id
            .filter(|id| !id.is_nil())
            .ok_or_else(|| conflict("legacy worker shutdown requires a current drain identity"))?;
        if !matches!(
            (phase.as_str(), revision),
            ("draining", 1) | ("database_drained", 2)
        ) || expected_drain_id.is_some_and(|expected| expected != drain_id)
        {
            return Err(conflict(
                "legacy worker shutdown requires the current drain",
            ));
        }
        // Never reopen, including after a failed or ambiguous acknowledgement.
        *closed = true;
        let Some(worker) = self.worker.identity.get().copied() else {
            if self.worker.instance_id.get().is_some() {
                return Err(conflict(
                    "legacy worker registration is unconfirmed; external shutdown evidence is required",
                ));
            }
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        };
        let receipt = persist_worker_shutdown(
            &transaction,
            backend,
            worker.id,
            worker.admission_revision,
            drain_id,
            LegacyWorkerShutdownSource::LocalComposition,
            self.infrastructure.now(),
        )
        .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(Some(receipt))
    }

    /// Trusted offline maintenance only. Never call based on lost heartbeat,
    /// timeout, an object observation, or a worker's unverified claim. The
    /// caller independently establishes irreversible worker cessation and
    /// retains an authenticated evidence package for this exact registration
    /// and drain. This API records that assertion, not its verification.
    pub async fn attest_legacy_worker_shutdown(
        &self,
        attestation: LegacyWorkerShutdownAttestation,
    ) -> Result<LegacyWorkerShutdownReceipt, ModuleInstallationError> {
        if attestation.worker.worker_instance_id.is_nil()
            || attestation.drain_id.is_nil()
            || attestation.evidence_id.is_nil()
            || attestation.attestor_id.is_nil()
            || !crate::installation::valid_digest(&attestation.evidence_digest)
        {
            return Err(conflict("invalid external legacy worker shutdown evidence"));
        }
        let (transaction, backend) = self.transaction().await?;
        let suffix = if backend == SupportedBackend::Postgres {
            " FOR SHARE NOWAIT"
        } else {
            ""
        };
        let authority = transaction.query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT phase,revision,drain_id FROM module_artifact_storage_cutover WHERE state_id='current'{suffix}"),
        )).await.map_err(store_error)?.ok_or_else(|| store_error("CAS cutover authority is missing"))?;
        let phase: String = authority.try_get("", "phase").map_err(store_error)?;
        let revision: i64 = authority.try_get("", "revision").map_err(store_error)?;
        if !matches!(
            (phase.as_str(), revision),
            ("draining", 1) | ("database_drained", 2)
        ) || backend
            .optional_uuid_from_row(&authority, "drain_id")
            .map_err(store_error)?
            != Some(attestation.drain_id)
        {
            return Err(conflict(
                "legacy worker shutdown requires the current drain",
            ));
        }
        let worker = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT admission_revision,registered_at FROM module_artifact_legacy_cas_workers
                     WHERE worker_instance_id={}", backend.placeholder(1)),
            vec![backend.uuid_value(attestation.worker.worker_instance_id)],
        )).await.map_err(store_error)?.ok_or_else(|| conflict("legacy worker registration is missing"))?;
        let admission_revision: i64 = worker
            .try_get("", "admission_revision")
            .map_err(store_error)?;
        if u64::try_from(admission_revision).map_err(store_error)?
            != attestation.worker.admission_revision
            || backend
                .datetime_from_row(&worker, "registered_at")
                .map_err(store_error)?
                != attestation.worker.registered_at
        {
            return Err(conflict(
                "external shutdown evidence does not match worker registration",
            ));
        }
        let receipt = persist_worker_shutdown(
            &transaction,
            backend,
            attestation.worker.worker_instance_id,
            admission_revision,
            attestation.drain_id,
            LegacyWorkerShutdownSource::ExternalAttestation {
                evidence_id: attestation.evidence_id,
                evidence_digest: attestation.evidence_digest,
                attestor_id: attestation.attestor_id,
            },
            self.infrastructure.now(),
        )
        .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }
}

/// The immutable manifest covers every physical target and every principal,
/// credential issuance path, signed URL and filesystem access path capable of
/// mutating the legacy published namespace. It also specifies generation
/// writer isolation. The package is held outside SQL; never include secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCredentialFencePlan {
    pub plan_id: Uuid,
    pub drain_id: Uuid,
    pub manifest_digest: String,
    pub planner_id: Uuid,
}

/// An immutable declaration, not proof that any provider policy is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCredentialFencePlanReceipt {
    pub plan: LegacyCredentialFencePlan,
    pub recorded_at: DateTime<Utc>,
}

/// Offline trusted authority assertion that the exact manifest has been
/// externally enforced, including denial of all legacy published-key
/// mutations by old/direct clients, reissuance paths and signed URLs,
/// and separation from generation writers. This does not prove that
/// previously accepted provider requests have completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCredentialFenceAttestation {
    pub plan: LegacyCredentialFencePlan,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCredentialFenceReceipt {
    pub attestation: LegacyCredentialFenceAttestation,
    pub recorded_at: DateTime<Utc>,
}

async fn lock_credential_fence_drain(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    drain_id: Uuid,
) -> Result<(), ModuleInstallationError> {
    // All credential fence commands serialize on the permanent authority
    // row. No storage I/O or credential administration runs in this txn.
    let suffix = if backend == SupportedBackend::Postgres {
        " FOR UPDATE NOWAIT"
    } else {
        ""
    };
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!(
                "SELECT phase,revision,drain_id FROM module_artifact_storage_cutover
                 WHERE state_id='current'{suffix}"
            ),
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| store_error("CAS cutover authority is missing"))?;
    let phase: String = row.try_get("", "phase").map_err(store_error)?;
    let revision: i64 = row.try_get("", "revision").map_err(store_error)?;
    if !matches!(
        (phase.as_str(), revision),
        ("draining", 1) | ("database_drained", 2)
    ) || backend
        .optional_uuid_from_row(&row, "drain_id")
        .map_err(store_error)?
        != Some(drain_id)
    {
        return Err(conflict(
            "legacy credential fencing requires the current drain",
        ));
    }
    Ok(())
}

async fn load_credential_fence_plan(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    drain_id: Uuid,
) -> Result<Option<LegacyCredentialFencePlanReceipt>, ModuleInstallationError> {
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT plan_id,manifest_digest,planner_id,recorded_at
                 FROM module_artifact_legacy_cas_credential_fence_plans WHERE drain_id={}",
                backend.placeholder(1)
            ),
            vec![backend.uuid_value(drain_id)],
        ))
        .await
        .map_err(store_error)?;
    row.map(|row| {
        Ok(LegacyCredentialFencePlanReceipt {
            plan: LegacyCredentialFencePlan {
                plan_id: backend
                    .uuid_from_row(&row, "plan_id")
                    .map_err(store_error)?,
                drain_id,
                manifest_digest: row.try_get("", "manifest_digest").map_err(store_error)?,
                planner_id: backend
                    .uuid_from_row(&row, "planner_id")
                    .map_err(store_error)?,
            },
            recorded_at: backend
                .datetime_from_row(&row, "recorded_at")
                .map_err(store_error)?,
        })
    })
    .transpose()
}

async fn load_credential_fence_receipt(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    plan: LegacyCredentialFencePlan,
) -> Result<Option<LegacyCredentialFenceReceipt>, ModuleInstallationError> {
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT plan_id,evidence_id,evidence_digest,attestor_id,recorded_at
                 FROM module_artifact_legacy_cas_credential_fence_receipts WHERE drain_id={}",
                backend.placeholder(1)
            ),
            vec![backend.uuid_value(plan.drain_id)],
        ))
        .await
        .map_err(store_error)?;
    row.map(|row| {
        if backend
            .uuid_from_row(&row, "plan_id")
            .map_err(store_error)?
            != plan.plan_id
        {
            return Err(store_error(
                "legacy credential fence receipt contradicts permanent plan",
            ));
        }
        Ok(LegacyCredentialFenceReceipt {
            attestation: LegacyCredentialFenceAttestation {
                plan,
                evidence_id: backend
                    .uuid_from_row(&row, "evidence_id")
                    .map_err(store_error)?,
                evidence_digest: row.try_get("", "evidence_digest").map_err(store_error)?,
                attestor_id: backend
                    .uuid_from_row(&row, "attestor_id")
                    .map_err(store_error)?,
            },
            recorded_at: backend
                .datetime_from_row(&row, "recorded_at")
                .map_err(store_error)?,
        })
    })
    .transpose()
}

impl ArtifactStorageCutoverService {
    /// Trusted offline maintenance only. Declare the complete immutable
    /// deployment manifest before applying any externally managed fence.
    /// No credentials or raw provider configuration are persisted.
    pub async fn declare_legacy_credential_fence(
        &self,
        plan: LegacyCredentialFencePlan,
    ) -> Result<LegacyCredentialFencePlanReceipt, ModuleInstallationError> {
        if plan.plan_id.is_nil()
            || plan.drain_id.is_nil()
            || plan.planner_id.is_nil()
            || !crate::installation::valid_digest(&plan.manifest_digest)
        {
            return Err(conflict("invalid legacy credential fence plan identity"));
        }
        let (transaction, backend) = self.transaction().await?;
        lock_credential_fence_drain(&transaction, backend, plan.drain_id).await?;
        let receipt = if let Some(existing) =
            load_credential_fence_plan(&transaction, backend, plan.drain_id).await?
        {
            if existing.plan != plan {
                return Err(conflict(
                    "legacy credential fence plan conflicts with permanent manifest",
                ));
            }
            existing
        } else {
            let recorded_at = self.infrastructure.now();
            let inserted = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO module_artifact_legacy_cas_credential_fence_plans
                         (drain_id,plan_id,manifest_digest,planner_id,recorded_at)
                         VALUES ({},{},{},{},{})",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                        backend.placeholder(4),
                        backend.placeholder(5)
                    ),
                    vec![
                        backend.uuid_value(plan.drain_id),
                        backend.uuid_value(plan.plan_id),
                        plan.manifest_digest.clone().into(),
                        backend.uuid_value(plan.planner_id),
                        backend.datetime_value(recorded_at),
                    ],
                ))
                .await
                .map_err(store_error)?;
            if inserted.rows_affected() != 1 {
                return Err(store_error("legacy credential fence plan was not recorded"));
            }
            load_credential_fence_plan(&transaction, backend, plan.drain_id)
                .await?
                .ok_or_else(|| store_error("legacy credential fence plan disappeared"))?
        };
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    /// Read the immutable declared plan independently of its attestation.
    pub async fn legacy_credential_fence_plan(
        &self,
        drain_id: Uuid,
    ) -> Result<Option<LegacyCredentialFencePlanReceipt>, ModuleInstallationError> {
        let (transaction, backend) = self.transaction().await?;
        let plan = load_credential_fence_plan(&transaction, backend, drain_id).await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// The caller must independently verify provider/OS enforcement over
    /// every target and principal in the exact manifest. A rotation request,
    /// expired credential, policy upload or SQL worker acknowledgement alone
    /// is insufficient. This records trusted evidence, does not verify it,
    /// revoke credentials or expose any production/browser transport.
    pub async fn attest_legacy_credential_fence(
        &self,
        attestation: LegacyCredentialFenceAttestation,
    ) -> Result<LegacyCredentialFenceReceipt, ModuleInstallationError> {
        if attestation.evidence_id.is_nil()
            || attestation.attestor_id.is_nil()
            || !crate::installation::valid_digest(&attestation.evidence_digest)
            || attestation.evidence_digest == attestation.plan.manifest_digest
        {
            return Err(conflict("invalid legacy credential fence evidence"));
        }
        let (transaction, backend) = self.transaction().await?;
        lock_credential_fence_drain(&transaction, backend, attestation.plan.drain_id).await?;
        let plan = load_credential_fence_plan(&transaction, backend, attestation.plan.drain_id)
            .await?
            .ok_or_else(|| conflict("legacy credential fence manifest is missing"))?;
        if plan.plan != attestation.plan {
            return Err(conflict(
                "legacy credential fence evidence does not match manifest",
            ));
        }
        let receipt = if let Some(existing) =
            load_credential_fence_receipt(&transaction, backend, plan.plan).await?
        {
            if existing.attestation != attestation {
                return Err(conflict(
                    "legacy credential fence evidence conflicts with permanent receipt",
                ));
            }
            existing
        } else {
            let recorded_at = self.infrastructure.now();
            let inserted = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO module_artifact_legacy_cas_credential_fence_receipts
                         (drain_id,plan_id,evidence_id,evidence_digest,attestor_id,recorded_at)
                         VALUES ({},{},{},{},{},{})",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                        backend.placeholder(4),
                        backend.placeholder(5),
                        backend.placeholder(6)
                    ),
                    vec![
                        backend.uuid_value(attestation.plan.drain_id),
                        backend.uuid_value(attestation.plan.plan_id),
                        backend.uuid_value(attestation.evidence_id),
                        attestation.evidence_digest.clone().into(),
                        backend.uuid_value(attestation.attestor_id),
                        backend.datetime_value(recorded_at),
                    ],
                ))
                .await
                .map_err(store_error)?;
            if inserted.rows_affected() != 1 {
                return Err(store_error(
                    "legacy credential fence evidence was not recorded",
                ));
            }
            load_credential_fence_receipt(&transaction, backend, attestation.plan)
                .await?
                .ok_or_else(|| store_error("legacy credential fence receipt disappeared"))?
        };
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    /// Read exact durable evidence without equating its presence with live
    /// provider enforcement. A future quiescence verifier must recheck it.
    pub async fn legacy_credential_fence_evidence(
        &self,
        drain_id: Uuid,
    ) -> Result<Option<LegacyCredentialFenceReceipt>, ModuleInstallationError> {
        let (transaction, backend) = self.transaction().await?;
        let receipt = if let Some(plan) =
            load_credential_fence_plan(&transaction, backend, drain_id).await?
        {
            load_credential_fence_receipt(&transaction, backend, plan.plan).await?
        } else {
            None
        };
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }
}
