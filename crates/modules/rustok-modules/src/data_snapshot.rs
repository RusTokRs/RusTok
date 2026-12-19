use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use object_store::{ObjectStoreExt, PutMode, path::Path};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
    Value as SqlValue,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

use rustok_api::manifest_hash::{canonical_manifest_snapshot_json, hash_manifest_snapshot};
use rustok_events::DomainEvent;
use rustok_storage::{ObjectKey, ObjectScope, ObjectZone, StorageRuntime};

use crate::backend::SupportedBackend;
use crate::data_snapshot_scan::{
    ScanCheckpoint, ScanPosition, SnapshotScanKind, advance_scan_checkpoint,
    load_scan_checkpoint_on,
};
use crate::{
    ArtifactDataError, ArtifactDataObject, ArtifactDataQuota, ArtifactDataRecord,
    ArtifactDataScope, ControlPlaneInfrastructure, ModuleCommandContext,
    data::{
        MAX_ARTIFACT_OBJECT_BYTES, artifact_data_value_size, configure_tenant_scope,
        namespace_lock_clause, private_object_key_state, retire_private_object_key, revision_value,
        uuid_from_row,
    },
    data_snapshot_intents::{
        ArtifactDataSnapshotIntentService, SnapshotCopyIntent, SnapshotCopyKind,
        SnapshotCopyRequest, mark_copy_intent_committed_on,
    },
};

const MAX_SNAPSHOT_RECORDS: usize = 1_000;
const MAX_SNAPSHOT_OBJECTS: usize = 64;
const MAX_SNAPSHOT_INDEX_ROWS: usize = 8_192;
const MAX_SNAPSHOT_OBJECT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SNAPSHOT_REASON_BYTES: usize = 2_000;
const MAX_SNAPSHOT_COLLECTION_BATCH: u32 = 100;
const MAX_SNAPSHOT_COLLECTION_SCAN: u32 = 1_000;
const MAX_POLICY_SNAPSHOT_ID_BYTES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotCreateRequest {
    pub scope: ArtifactDataScope,
    pub expected_namespace_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
    pub retain_until: DateTime<Utc>,
    pub legal_hold: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshot {
    pub snapshot_id: Uuid,
    pub scope: ArtifactDataScope,
    pub source_namespace_revision: u64,
    pub retention_revision: u64,
    pub manifest_digest: String,
    pub structured_record_count: u64,
    pub object_count: u64,
    pub total_object_bytes: u64,
    pub retain_until: DateTime<Utc>,
    pub legal_hold: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreRequest {
    pub snapshot_id: Uuid,
    pub target: ArtifactDataScope,
    pub expected_namespace_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
}

/// Cancel a standalone restore; the selected API determines whether this
/// starts a drain or completes cancellation before any copy reservation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDataRestoreCancelRequest {
    pub restore: ArtifactDataRestoreRequest,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreCancellation {
    pub snapshot_id: Uuid,
    pub restore_id: Uuid,
    pub cancelled_at: DateTime<Utc>,
}

/// Durable admission closure, not a completed cancellation or cleanup receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreDrain {
    pub snapshot_id: Uuid,
    pub restore_id: Uuid,
    pub cancel_id: Uuid,
    pub started_at: DateTime<Utc>,
}

/// Advisory SQL-side cleanup inventory. It is NOT deletion authorization,
/// proof of external quiescence, or a durable retirement claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreCleanupPreflight {
    pub drain: ArtifactDataRestoreDrain,
    pub reserved_objects: u64,
    pub inventory_digest: String,
}

/// External evidence must bind the exact owner-derived inventory and prove
/// that no admitted, legacy or provider-side writer can ever affect its keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDataRestoreCleanupEvidence {
    pub inventory_digest: String,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
}

/// Durable authorization and terminal allocation decision, not deletion proof.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreCleanupAuthorization {
    pub preflight: ArtifactDataRestoreCleanupPreflight,
    pub evidence: ArtifactDataRestoreCleanupEvidence,
    pub authorized_at: DateTime<Utc>,
}

/// Immutable observation of logical absence through the configured object
/// store, not proof of noncurrent-version erasure or durable media reclamation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreCleanupAbsence {
    pub authorization: ArtifactDataRestoreCleanupAuthorization,
    pub observed_at: DateTime<Utc>,
}

/// Exact durable DELETE dispatch identity supplied to the independent verifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreDeleteIdentity {
    pub scope: ArtifactDataScope,
    pub authorization: ArtifactDataRestoreCleanupAuthorization,
    pub storage_key: String,
    pub started_at: DateTime<Utc>,
}

/// Attestation that the original dispatch cannot start or have further effects.
/// It is not a provider acknowledgement or authorization for another DELETE.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDataRestoreDeleteReconciliation {
    pub storage_key: String,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreDeleteReconciliationReceipt {
    pub identity: ArtifactDataRestoreDeleteIdentity,
    pub attestation: ArtifactDataRestoreDeleteReconciliation,
    pub recorded_at: DateTime<Utc>,
}

/// Commercial AWS, exact non-null physical version. Region, plan and
/// executor are bound to the attempt but do not reset physical uniqueness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDataRestoreVersionAttempt {
    pub attempt_id: Uuid,
    pub executor_id: Uuid,
    pub bucket_owner: String,
    pub bucket: String,
    pub region: String,
    pub storage_key: String,
    pub version_id: String,
    pub delete_marker: bool,
    pub plan_digest: String,
    pub fence_digest: String,
    pub deployment_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreVersionIdentity {
    pub scope: ArtifactDataScope,
    pub absence: ArtifactDataRestoreCleanupAbsence,
    pub attempt: ArtifactDataRestoreVersionAttempt,
    pub started_at: DateTime<Utc>,
}

/// Independently authenticated terminal observation, not a claim of erasure.
/// Must prove the original executor cannot dispatch or cause further effects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDataRestoreVersionSettlement {
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreVersionReceipt {
    pub identity: ArtifactDataRestoreVersionIdentity,
    pub settlement: ArtifactDataRestoreVersionSettlement,
    pub recorded_at: DateTime<Utc>,
}

/// Host-only authorization. Verify independently retained external evidence
/// for the exact restore, inventory and keys, including older unjournaled
/// dispatches and outstanding provider requests, bound to the same trusted
/// storage deployment used for the original allocations. The evidence digest
/// must bind this independently verified deployment and the actual runtime
/// supplied at every authorization/execution call (including before DELETE).
/// A role, elapsed time or an absent HEAD result is insufficient. No default
/// implementation exists.
#[async_trait]
pub trait ArtifactDataRestoreCleanupAuthorizer: Send + Sync {
    async fn authorize_cleanup_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactDataRestoreCancelRequest,
        storage: &StorageRuntime,
        preflight: &ArtifactDataRestoreCleanupPreflight,
        target_keys: &[String],
        evidence: &ArtifactDataRestoreCleanupEvidence,
    ) -> Result<(), ArtifactDataError>;

    /// Independently verify the complete platform-wide sealed journal inventory,
    /// exact export bytes and source identities, and that every legacy
    /// dispatcher, credential and in-flight request is fenced. Empty inventory
    /// requires proof that no historical dispatch exists. Tenant authority
    /// and operator assertions alone are insufficient.
    async fn authorize_version_history_import_on(
        &self,
        _transaction: &DatabaseTransaction,
        _request: &crate::ArtifactDataRestoreVersionHistoryImport,
    ) -> Result<(), ArtifactDataError> {
        Err(ArtifactDataError::PolicyDenied)
    }

    /// Verify the exact reviewed provider plan, runtime/deployment, fence,
    /// retention policy, executor identity and exclusive dispatch channel.
    /// An offline CLI report or caller-selected role is not authorization.
    async fn authorize_version_attempt_on(
        &self,
        _transaction: &DatabaseTransaction,
        _storage: &StorageRuntime,
        _scope: &ArtifactDataScope,
        _absence: &ArtifactDataRestoreCleanupAbsence,
        _attempt: &ArtifactDataRestoreVersionAttempt,
        _installation: &crate::AwsRestoreVersionInstallation,
        _raw_plan: &[u8],
    ) -> Result<(), ArtifactDataError> {
        Err(ArtifactDataError::PolicyDenied)
    }

    /// Independently authorize the pinned concrete issuer, its exact role
    /// trust, deployment and session policy commitment. Verify external IAM
    /// administrator/legacy session exclusion, including historical issuer
    /// identities not present in older database journals; readback alone is insufficient.
    /// This callback cannot supply credentials or dispatch STS.
    async fn authorize_version_issuer_on(
        &self,
        _transaction: &DatabaseTransaction,
        _scope: &ArtifactDataScope,
        _attempt: &ArtifactDataRestoreVersionAttempt,
        _issuer: &crate::AwsStsRestoreVersionIssuer,
        _issuance_digest: &str,
    ) -> Result<(), ArtifactDataError> {
        Err(ArtifactDataError::PolicyDenied)
    }

    /// Authenticate terminal effect evidence independently of the executor,
    /// including paused dispatchers and in-flight provider requests. This
    /// does not certify that all historical versions are absent.
    async fn authorize_version_settlement_on(
        &self,
        _transaction: &DatabaseTransaction,
        _storage: &StorageRuntime,
        _identity: &ArtifactDataRestoreVersionIdentity,
        _settlement: &ArtifactDataRestoreVersionSettlement,
    ) -> Result<(), ArtifactDataError> {
        Err(ArtifactDataError::PolicyDenied)
    }

    /// Independently authenticate evidence that this exact original dispatch
    /// cannot start or cause any further provider effects, including a paused
    /// process between reservation and dispatch and SDK/provider retries.
    /// Mere HEAD absence, age, policy readback, or caller role is insufficient.
    /// Default deny; this decision cannot authorize another DELETE.
    async fn authorize_delete_reconciliation_on(
        &self,
        _transaction: &DatabaseTransaction,
        _storage: &StorageRuntime,
        _identity: &ArtifactDataRestoreDeleteIdentity,
        _attestation: &ArtifactDataRestoreDeleteReconciliation,
    ) -> Result<(), ArtifactDataError> {
        Err(ArtifactDataError::PolicyDenied)
    }

    /// Authenticate independently retained completion evidence for this exact
    /// storage runtime, authorization, and absence observation. Verify that
    /// writer exclusion remains effective and provider-specific durability,
    /// recovery and version-retention requirements are met. Default deny.
    async fn authorize_finalization_on(
        &self,
        _transaction: &DatabaseTransaction,
        _request: &ArtifactDataRestoreCancelRequest,
        _storage: &StorageRuntime,
        _absence: &ArtifactDataRestoreCleanupAbsence,
        _target_keys: &[String],
        _completion_digest: &str,
    ) -> Result<(), ArtifactDataError> {
        Err(ArtifactDataError::PolicyDenied)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRestoreResult {
    pub snapshot_id: Uuid,
    pub namespace_revision: u64,
    pub restored_records: u64,
    pub restored_objects: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotRetentionUpdateRequest {
    pub tenant_id: Uuid,
    pub snapshot_id: Uuid,
    pub expected_retention_revision: u64,
    pub extend_retain_until: Option<DateTime<Utc>>,
    pub legal_hold: Option<bool>,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotRetention {
    pub snapshot_id: Uuid,
    pub retention_revision: u64,
    pub retain_until: DateTime<Utc>,
    pub legal_hold: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotCollectionRequest {
    pub tenant_id: Uuid,
    pub context: ModuleCommandContext,
    pub reason: String,
    pub policy_snapshot_id: String,
    pub limit: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotCollectionResult {
    pub collected: u64,
    pub retained: u64,
    pub resumed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotCollectionCandidate {
    pub snapshot_id: Uuid,
    pub scope: ArtifactDataScope,
    pub retention_revision: u64,
    pub retain_until: DateTime<Utc>,
    pub legal_hold: bool,
    pub object_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotCollectionRule {
    pub audit_hold: bool,
    pub rollback_hold: bool,
    pub collection_approved: bool,
}

#[async_trait]
pub trait ArtifactDataSnapshotRetentionAuthorizer: Send + Sync {
    async fn authorize_retention_update(
        &self,
        request: &ArtifactDataSnapshotRetentionUpdateRequest,
    ) -> Result<(), ArtifactDataError>;
}

#[async_trait]
pub trait ArtifactDataSnapshotCollectionPolicy: Send + Sync {
    fn snapshot_id(&self) -> &str;

    async fn may_collect(
        &self,
        candidate: &ArtifactDataSnapshotCollectionCandidate,
    ) -> Result<bool, ArtifactDataError>;
}

#[async_trait]
pub trait ArtifactDataSnapshotCollectionAuthorizer: Send + Sync {
    async fn authorize_collection(
        &self,
        request: &ArtifactDataSnapshotCollectionRequest,
    ) -> Result<(), ArtifactDataError>;
}

pub struct SnapshotArtifactDataSnapshotCollectionPolicy {
    snapshot_id: String,
    rules: HashMap<Uuid, ArtifactDataSnapshotCollectionRule>,
}

impl SnapshotArtifactDataSnapshotCollectionPolicy {
    pub fn new(
        snapshot_id: String,
        rules: HashMap<Uuid, ArtifactDataSnapshotCollectionRule>,
    ) -> Result<Self, ArtifactDataError> {
        if !valid_policy_snapshot_id(&snapshot_id) {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        Ok(Self { snapshot_id, rules })
    }
}

#[async_trait]
impl ArtifactDataSnapshotCollectionPolicy for SnapshotArtifactDataSnapshotCollectionPolicy {
    fn snapshot_id(&self) -> &str {
        &self.snapshot_id
    }

    async fn may_collect(
        &self,
        candidate: &ArtifactDataSnapshotCollectionCandidate,
    ) -> Result<bool, ArtifactDataError> {
        Ok(self.rules.get(&candidate.snapshot_id).is_some_and(|rule| {
            rule.collection_approved && !rule.audit_hold && !rule.rollback_hold
        }))
    }
}

#[async_trait]
pub trait ArtifactDataSnapshotAuthorizer: Send + Sync {
    async fn authorize_snapshot(
        &self,
        request: &ArtifactDataSnapshotCreateRequest,
    ) -> Result<(), ArtifactDataError>;

    async fn authorize_restore(
        &self,
        request: &ArtifactDataRestoreRequest,
    ) -> Result<ArtifactDataQuota, ArtifactDataError>;

    /// Cancellation is separately privileged; existing host implementations
    /// remain fail-closed until they explicitly compose this authorization.
    async fn authorize_cancel_restore_on(
        &self,
        _transaction: &DatabaseTransaction,
        _request: &ArtifactDataRestoreCancelRequest,
    ) -> Result<(), ArtifactDataError> {
        Err(ArtifactDataError::PolicyDenied)
    }
}

#[derive(Clone)]
pub struct SeaOrmArtifactDataSnapshotService<A> {
    db: DatabaseConnection,
    storage: StorageRuntime,
    authorizer: A,
    infrastructure: ControlPlaneInfrastructure,
}

impl<A> SeaOrmArtifactDataSnapshotService<A>
where
    A: ArtifactDataSnapshotAuthorizer,
{
    pub fn new(db: DatabaseConnection, storage: StorageRuntime, authorizer: A) -> Self {
        let infrastructure = ControlPlaneInfrastructure::for_database(db.clone());
        Self::with_infrastructure(db, storage, authorizer, infrastructure)
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        storage: StorageRuntime,
        authorizer: A,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            storage,
            authorizer,
            infrastructure,
        }
    }

    pub async fn create(
        &self,
        request: ArtifactDataSnapshotCreateRequest,
    ) -> Result<ArtifactDataSnapshot, ArtifactDataError> {
        validate_create_request(&request)?;
        self.authorizer.authorize_snapshot(&request).await?;
        let request_digest = crate::idempotency::semantic_request_digest(&request)
            .map_err(snapshot_storage_error)?;
        let snapshot_id = self.stage_snapshot(&request, &request_digest).await?;
        self.copy_snapshot_objects(request.scope.tenant_id, snapshot_id)
            .await?;
        self.finalize_snapshot(request.scope.tenant_id, snapshot_id)
            .await
    }

    pub async fn restore(
        &self,
        request: ArtifactDataRestoreRequest,
    ) -> Result<ArtifactDataRestoreResult, ArtifactDataError> {
        validate_restore_request(&request)?;
        let quota = self.authorizer.authorize_restore(&request).await?;
        let request_digest = crate::idempotency::semantic_request_digest(&request)
            .map_err(snapshot_storage_error)?;
        if let Some(result) = self
            .find_restore_operation(&request, &request_digest)
            .await?
        {
            return Ok(result);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, request.target.tenant_id).await?;
        if let Some(result) =
            admit_restore_namespace(&transaction, &request, &request_digest).await?
        {
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(result);
        }
        ensure_namespace_empty(&transaction, &request.target).await?;
        let row =
            lock_snapshot(&transaction, request.target.tenant_id, request.snapshot_id).await?;
        let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
        if status != "ready" {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let snapshot = snapshot_from_row(&row, backend)?;
        if snapshot.scope.tenant_id != request.target.tenant_id
            || snapshot.scope.data_owner_id != request.target.data_owner_id
            || snapshot.scope.data_contract_digest != request.target.data_contract_digest
            || snapshot.scope.namespace_instance_id == request.target.namespace_instance_id
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        // Refuse an invalid or over-quota manifest before creating a durable
        // hold, reserving physical keys or writing any restore bytes.
        let manifest =
            load_manifest(&transaction, request.target.tenant_id, request.snapshot_id).await?;
        if !manifest_within_limits(&manifest)
            || digest_json(&manifest.logical())? != snapshot.manifest_digest
            || !manifest_matches_snapshot(&manifest, &snapshot)
            || manifest
                .objects
                .iter()
                .any(|object| object.snapshot_storage_key.is_none())
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        enforce_restore_quota(&manifest, quota)?;
        let objects = manifest.objects;
        reserve_restore_snapshot_hold_on(&transaction, &request, &request_digest).await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        let copied = match self
            .copy_restore_objects(&request, &request_digest, &snapshot.scope, &objects)
            .await
        {
            Ok(copied) => copied,
            Err(error) => {
                // A concurrent exact retry may have committed and released the
                // source hold while this attempt was copying. Only the durable
                // matching operation receipt can turn that failure into replay.
                if let Some(result) = self
                    .find_restore_operation(&request, &request_digest)
                    .await?
                {
                    return Ok(result);
                }
                return Err(error);
            }
        };
        // Reservations and bytes survive an uncertain metadata commit. They are
        // reconciled from exact parent metadata, never deleted because commit failed.
        self.commit_restore(
            &request,
            &request_digest,
            &snapshot,
            &objects,
            &copied,
            quota,
        )
        .await
    }

    /// Terminal cancellation before the first external-copy reservation.
    /// Once any intent exists, the owner cannot infer quiescence from age,
    /// missing bytes or an error. This API leaves those holds untouched.
    pub async fn cancel_restore_before_copy(
        &self,
        request: ArtifactDataRestoreCancelRequest,
    ) -> Result<ArtifactDataRestoreCancellation, ArtifactDataError> {
        let restore = &request.restore;
        validate_restore_request(restore)?;
        let tenant_id = restore.target.tenant_id;
        if !valid_command_context(tenant_id, &request.context)
            || !valid_reason(&request.reason)
            || request.context.idempotency_key == restore.context.idempotency_key
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let restore_digest =
            crate::idempotency::semantic_request_digest(restore).map_err(snapshot_storage_error)?;
        // Bind the original semantic digest and explicit operation ID rather
        // than nesting retry-specific trace/reason fields in replay identity.
        let cancel_digest = digest_json(&serde_json::json!({
            "restore_id": restore.context.idempotency_key,
            "restore_digest": restore_digest,
            "actor_id": request.context.actor_id,
        }))?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        if !lock_restore_target_identity(&transaction, restore).await? {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        self.authorizer
            .authorize_cancel_restore_on(&transaction, &request)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        values.push(backend.uuid_value(request.context.idempotency_key));
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT * FROM module_artifact_data_restore_cancellations
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                  AND (restore_id={} OR cancel_id={})",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                    mark(5)
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if let Some(row) = row {
            if uuid_from_row(&row, "restore_id", backend)? != restore.context.idempotency_key
                || uuid_from_row(&row, "cancel_id", backend)? != request.context.idempotency_key
                || uuid_from_row(&row, "snapshot_id", backend)? != restore.snapshot_id
                || row
                    .try_get::<String>("", "cancel_request_digest")
                    .map_err(snapshot_storage_error)?
                    != cancel_digest
                || row
                    .try_get::<String>("", "restore_request_digest")
                    .map_err(snapshot_storage_error)?
                    != restore_digest
            {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            let receipt = ArtifactDataRestoreCancellation {
                snapshot_id: restore.snapshot_id,
                restore_id: restore.context.idempotency_key,
                cancelled_at: datetime_from_row(&row, "cancelled_at", backend)?,
            };
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(receipt);
        }
        if find_restore_operation_in(&transaction, restore, &restore_digest)
            .await?
            .is_some()
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        // Post-purge recovery owns a second hold and a separate cutover
        // lifecycle. It must not be partially cancelled via this API.
        let recovery = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 FROM module_artifact_data_namespace_recovery_operations
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} LIMIT 1",
                    mark(1),
                    mark(2),
                    mark(3)
                ),
                scope_values(&restore.target, backend)?,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if recovery.is_some() {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        // UPDATE acquires the same hold row lock as the copy-insert trigger.
        // It is not visible outside this transaction until absence of *all*
        // intents for this operation has been established. A rejected cancel
        // rolls the release back together with every other change.
        release_restore_snapshot_hold_on(&transaction, restore, &restore_digest).await?;
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        let intent = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 FROM module_artifact_data_snapshot_copy_intents
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                  AND operation_id={} AND operation_kind='restore' LIMIT 1",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4)
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if intent.is_some() {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let cancelled_at = self.infrastructure.now();
        let mut values = scope_values(&restore.target, backend)?;
        values.extend([
            backend.uuid_value(restore.context.idempotency_key),
            backend.uuid_value(restore.snapshot_id),
            restore_digest.into(),
            backend.uuid_value(request.context.idempotency_key),
            cancel_digest.into(),
            backend.uuid_value(request.context.actor_id),
            request.context.trace_id.clone().into(),
            backend.uuid_value(request.context.correlation_id),
            request.reason.into(),
            backend.datetime_value(cancelled_at),
        ]);
        let placeholders = (1..=values.len()).map(mark).collect::<Vec<_>>().join(", ");
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_restore_cancellations
                (tenant_id,data_owner_id,namespace_instance_id,restore_id,snapshot_id,
                 restore_request_digest,cancel_id,cancel_request_digest,actor_id,trace_id,
                 correlation_id,reason,cancelled_at) VALUES ({placeholders})"
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        // Read back the persisted time so retries are identical even if the
        // backend rounds timestamp precision.
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        let row = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT cancelled_at FROM module_artifact_data_restore_cancellations
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} AND restore_id={}",
                mark(1), mark(2), mark(3), mark(4)),
            values,
        )).await.map_err(snapshot_storage_error)?.ok_or(ArtifactDataError::RestorePrecondition)?;
        let receipt = ArtifactDataRestoreCancellation {
            snapshot_id: restore.snapshot_id,
            restore_id: restore.context.idempotency_key,
            cancelled_at: datetime_from_row(&row, "cancelled_at", backend)?,
        };
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(receipt)
    }

    /// First phase of standalone cancellation. Permanently close copy/PUT
    /// admission while retaining the exact source hold and all physical bytes.
    pub async fn begin_restore_cancellation(
        &self,
        request: ArtifactDataRestoreCancelRequest,
    ) -> Result<ArtifactDataRestoreDrain, ArtifactDataError> {
        let restore = &request.restore;
        validate_restore_request(restore)?;
        let tenant_id = restore.target.tenant_id;
        if !valid_command_context(tenant_id, &request.context)
            || !valid_reason(&request.reason)
            || request.context.idempotency_key == restore.context.idempotency_key
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let restore_digest =
            crate::idempotency::semantic_request_digest(restore).map_err(snapshot_storage_error)?;
        let cancel_digest = digest_json(&serde_json::json!({
            "restore_id": restore.context.idempotency_key,
            "restore_digest": restore_digest,
            "actor_id": request.context.actor_id,
        }))?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        if !lock_restore_target_identity(&transaction, restore).await? {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        self.authorizer
            .authorize_cancel_restore_on(&transaction, &request)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        let hold = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT * FROM module_artifact_data_snapshot_holds
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                  AND holder_kind='restore' AND holder_id={}",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4)
                ),
                values.clone(),
            ))
            .await
            .map_err(snapshot_storage_error)?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        if uuid_from_row(&hold, "snapshot_id", backend)? != restore.snapshot_id
            || hold
                .try_get::<String>("", "request_digest")
                .map_err(snapshot_storage_error)?
                != restore_digest
        {
            return Err(ArtifactDataError::IdempotencyConflict);
        }
        if let Some(id) = backend
            .optional_uuid_from_row(&hold, "drain_cancel_id")
            .map_err(snapshot_storage_error)?
        {
            if id != request.context.idempotency_key
                || hold
                    .try_get::<String>("", "drain_request_digest")
                    .map_err(snapshot_storage_error)?
                    != cancel_digest
            {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            let receipt = ArtifactDataRestoreDrain {
                snapshot_id: restore.snapshot_id,
                restore_id: restore.context.idempotency_key,
                cancel_id: id,
                started_at: datetime_from_row(&hold, "drain_started_at", backend)?,
            };
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(receipt);
        }
        // Exclude separately owned post-purge recovery targets and completed
        // restores. The namespace lock orders this with restore admission/commit.
        let recovery = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 FROM module_artifact_data_namespace_recovery_operations
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} LIMIT 1",
                    mark(1),
                    mark(2),
                    mark(3)
                ),
                scope_values(&restore.target, backend)?,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if recovery.is_some()
            || admit_restore_namespace(&transaction, restore, &restore_digest)
                .await?
                .is_some()
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        ensure_namespace_empty(&transaction, &restore.target).await?;
        // Canonical order: target namespace, source snapshot, exact hold.
        // PUT admission takes source then hold; copy reservation takes hold.
        let snapshot = lock_snapshot(&transaction, tenant_id, restore.snapshot_id).await?;
        if snapshot
            .try_get::<String>("", "status")
            .map_err(snapshot_storage_error)?
            != "ready"
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        values.extend([
            backend.uuid_value(restore.snapshot_id),
            restore_digest.into(),
            backend.uuid_value(request.context.idempotency_key),
            cancel_digest.into(),
            backend.uuid_value(request.context.actor_id),
            request.context.trace_id.clone().into(),
            backend.uuid_value(request.context.correlation_id),
            request.reason.into(),
        ]);
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_data_snapshot_holds SET
                drain_cancel_id={},drain_request_digest={},drain_actor_id={},
                drain_trace_id={},drain_correlation_id={},drain_reason={},drain_started_at={}
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                AND holder_kind='restore' AND holder_id={} AND snapshot_id={} AND request_digest={}
                AND released_at IS NULL AND drain_cancel_id IS NULL",
                    mark(7),
                    mark(8),
                    mark(9),
                    mark(10),
                    mark(11),
                    mark(12),
                    backend.now_sql(),
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                    mark(5),
                    mark(6)
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if updated.rows_affected() != 1 {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT drain_started_at FROM module_artifact_data_snapshot_holds
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                AND holder_kind='restore' AND holder_id={}",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4)
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        let receipt = ArtifactDataRestoreDrain {
            snapshot_id: restore.snapshot_id,
            restore_id: restore.context.idempotency_key,
            cancel_id: request.context.idempotency_key,
            started_at: datetime_from_row(&row, "drain_started_at", backend)?,
        };
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(receipt)
    }

    /// Inspect a previously closed standalone restore. No storage requests,
    /// retirement, publication, cancellation receipts or hold release occur.
    /// A destructive phase must recheck this inventory under the same fences
    /// and independently establish external writer quiescence.
    pub async fn preflight_restore_cleanup(
        &self,
        request: ArtifactDataRestoreCancelRequest,
    ) -> Result<ArtifactDataRestoreCleanupPreflight, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, &request).await?;
        let (receipt, _) = self
            .inspect_restore_cleanup_on(
                &transaction,
                &request,
                &restore_digest,
                &cancel_digest,
                false,
            )
            .await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(receipt)
    }

    /// Authorize and irreversibly abandon the exact reserved keys in one
    /// transaction. No provider I/O or hold release occurs. A retry with the
    /// same evidence returns the original durable decision; never reconstruct
    /// authorization from a newly observed inventory or from key state alone.
    pub async fn authorize_restore_cleanup(
        &self,
        request: ArtifactDataRestoreCancelRequest,
        evidence: ArtifactDataRestoreCleanupEvidence,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<ArtifactDataRestoreCleanupAuthorization, ArtifactDataError> {
        if evidence.evidence_id.is_nil()
            || !crate::installation::valid_digest(&evidence.evidence_digest)
            || !crate::installation::valid_digest(&evidence.inventory_digest)
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, &request).await?;
        let restore = &request.restore;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        if let Some((receipt, target_keys)) = self
            .load_restore_cleanup_authorization_on(
                &transaction,
                &request,
                &evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
        {
            authorizer
                .authorize_cleanup_on(
                    &transaction,
                    &request,
                    &self.storage,
                    &receipt.preflight,
                    &target_keys,
                    &evidence,
                )
                .await?;
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(receipt);
        }

        let reused_evidence = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 FROM module_artifact_data_restore_cleanup_authorizations
                WHERE tenant_id={} AND evidence_id={}",
                    mark(1),
                    mark(2)
                ),
                vec![
                    backend.uuid_value(restore.target.tenant_id),
                    backend.uuid_value(evidence.evidence_id),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if reused_evidence.is_some() {
            return Err(ArtifactDataError::IdempotencyConflict);
        }
        let (preflight, target_keys) = self
            .inspect_restore_cleanup_on(
                &transaction,
                &request,
                &restore_digest,
                &cancel_digest,
                false,
            )
            .await?;
        if preflight.inventory_digest != evidence.inventory_digest {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        authorizer
            .authorize_cleanup_on(
                &transaction,
                &request,
                &self.storage,
                &preflight,
                &target_keys,
                &evidence,
            )
            .await?;

        // The same target, source and hold locks remain held through all
        // allocations and the immutable decision. Any error rolls back all.
        for key in &target_keys {
            let mut key_values = scope_values(&restore.target, backend)?;
            key_values.push(key.clone().into());
            let updated = transaction.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE module_artifact_data_physical_keys SET abandoned_at={}
                    WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} AND storage_key={}
                      AND state='reserved' AND retired_at IS NULL AND abandoned_at IS NULL",
                    backend.lease_now_sql(),mark(1),mark(2),mark(3),mark(4)),
                key_values,
            )).await.map_err(snapshot_storage_error)?;
            if updated.rows_affected() != 1 {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
        }
        let target_keys_json =
            serde_json::to_string(&target_keys).map_err(snapshot_storage_error)?;
        let mut insert = values.clone();
        insert.extend([
            backend.uuid_value(restore.snapshot_id),
            backend.uuid_value(request.context.idempotency_key),
            restore_digest.into(),
            cancel_digest.into(),
            evidence.inventory_digest.clone().into(),
            revision_value(preflight.reserved_objects)?,
            backend.uuid_value(evidence.evidence_id),
            evidence.evidence_digest.clone().into(),
            target_keys_json.into(),
            backend.datetime_value(preflight.drain.started_at),
        ]);
        let placeholders = (1..=insert.len()).map(mark).collect::<Vec<_>>().join(", ");
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_restore_cleanup_authorizations
                (tenant_id,data_owner_id,namespace_instance_id,restore_id,snapshot_id,cancel_id,
                 restore_request_digest,cancel_request_digest,inventory_digest,reserved_objects,
                 evidence_id,evidence_digest,target_keys_json,drain_started_at,authorized_at)
                VALUES ({placeholders},{})",
                    backend.lease_now_sql()
                ),
                insert,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        let row = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT authorized_at FROM module_artifact_data_restore_cleanup_authorizations
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} AND restore_id={}",
                mark(1),mark(2),mark(3),mark(4)),
            values,
        )).await.map_err(snapshot_storage_error)?.ok_or(ArtifactDataError::SnapshotIntegrity)?;
        let receipt = ArtifactDataRestoreCleanupAuthorization {
            preflight,
            evidence,
            authorized_at: datetime_from_row(&row, "authorized_at", backend)?,
        };
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(receipt)
    }

    /// Resume a previously authorized cleanup, bounded by the immutable
    /// inventory. No database transaction spans provider I/O. Replays before
    /// the observation commit skip already absent objects; a completed
    /// observation is rechecked but never silently rewritten. The hold remains.
    pub async fn execute_restore_cleanup(
        &self,
        request: ArtifactDataRestoreCancelRequest,
        evidence: ArtifactDataRestoreCleanupEvidence,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<ArtifactDataRestoreCleanupAbsence, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, &request).await?;
        let (authorization, keys) = self
            .load_restore_cleanup_authorization_on(
                &transaction,
                &request,
                &evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        authorizer
            .authorize_cleanup_on(
                &transaction,
                &request,
                &self.storage,
                &authorization.preflight,
                &keys,
                &evidence,
            )
            .await?;
        let completed =
            load_restore_cleanup_absence_on(&transaction, &request.restore, &authorization).await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;

        // A durable per-key dispatch reservation prevents competing workers
        // and uncertain returns from issuing another logical delete. A prior
        // absence or returned delete is not authority to hide reappearance.
        let paths: Vec<_> = keys.iter().map(|key| Path::from(key.as_str())).collect();
        if self.storage.kind == rustok_storage::StorageKind::Local && !paths.is_empty() {
            self.storage
                .inspect_local_cleanup_paths(&paths)
                .await
                .map_err(snapshot_storage_error)?;
        }
        if completed.is_none() {
            for key in &keys {
                let path = Path::from(key.as_str());
                match self.storage.objects.head(&path).await {
                    Err(object_store::Error::NotFound { .. }) => continue,
                    Ok(_) => {}
                    Err(error) => return Err(snapshot_storage_error(error)),
                }
                self.reserve_restore_delete(
                    &request,
                    &evidence,
                    &authorization,
                    &keys,
                    key,
                    authorizer,
                )
                .await?;
                match self.storage.objects.delete(&path).await {
                    Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
                    Err(error) => return Err(snapshot_storage_error(error)),
                }
                self.settle_restore_delete(
                    &request,
                    &evidence,
                    &authorization,
                    &keys,
                    key,
                    authorizer,
                )
                .await?;
            }
        }
        // Confirm the whole inventory, not just successful delete responses.
        // This shared owner helper accepts only an actual NotFound.
        for key in &keys {
            crate::collection_absence::confirm_absence(&self.storage, &Path::from(key.as_str()))
                .await
                .map_err(snapshot_storage_error)?;
        }

        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, &request).await?;
        let (current, current_keys) = self
            .load_restore_cleanup_authorization_on(
                &transaction,
                &request,
                &evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        if current != authorization || current_keys != keys {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        authorizer
            .authorize_cleanup_on(
                &transaction,
                &request,
                &self.storage,
                &current.preflight,
                &current_keys,
                &evidence,
            )
            .await?;
        ensure_restore_deletes_settled(&transaction, &request.restore).await?;
        let observed_at = match load_restore_cleanup_absence_on(
            &transaction,
            &request.restore,
            &current,
        )
        .await?
        {
            Some(time) => time,
            None => {
                let restore = &request.restore;
                let backend = SupportedBackend::new(transaction.get_database_backend())
                    .map_err(snapshot_storage_error)?;
                let mark = |n| backend.placeholder(n);
                let mut values = scope_values(&restore.target, backend)?;
                values.extend([
                    backend.uuid_value(restore.context.idempotency_key),
                    backend.uuid_value(request.context.idempotency_key),
                    backend.uuid_value(evidence.evidence_id),
                    evidence.inventory_digest.clone().into(),
                    revision_value(current.preflight.reserved_objects)?,
                ]);
                let placeholders = (1..=values.len()).map(mark).collect::<Vec<_>>().join(", ");
                transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!(
                            "INSERT INTO module_artifact_data_restore_cleanup_absences
                        (tenant_id,data_owner_id,namespace_instance_id,restore_id,cancel_id,
                         evidence_id,inventory_digest,object_count,observed_at)
                        VALUES ({placeholders},{})",
                            backend.lease_now_sql()
                        ),
                        values,
                    ))
                    .await
                    .map_err(snapshot_storage_error)?;
                load_restore_cleanup_absence_on(&transaction, restore, &current)
                    .await?
                    .ok_or(ArtifactDataError::SnapshotIntegrity)?
            }
        };
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(ArtifactDataRestoreCleanupAbsence {
            authorization: current,
            observed_at,
        })
    }

    /// Finish a drained standalone restore only after the separate absence
    /// observation and independently verified completion evidence. The
    /// terminal cancellation row releases the exact hold in the same SQL
    /// statement. Historical replay does not depend on a surviving snapshot.
    pub async fn finalize_restore_cleanup(
        &self,
        request: ArtifactDataRestoreCancelRequest,
        evidence: ArtifactDataRestoreCleanupEvidence,
        completion_digest: String,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<ArtifactDataRestoreCancellation, ArtifactDataError> {
        if !crate::installation::valid_digest(&completion_digest) {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, &request).await?;
        if let Some(receipt) = load_restore_cleanup_finalization_on(
            &transaction,
            &request,
            &evidence,
            &completion_digest,
            &restore_digest,
            &cancel_digest,
        )
        .await?
        {
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(receipt);
        }
        let (authorization, keys) = self
            .load_restore_cleanup_authorization_on(
                &transaction,
                &request,
                &evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        ensure_restore_deletes_settled(&transaction, &request.restore).await?;
        ensure_restore_versions_settled(&transaction, &request.restore).await?;
        if self
            .storage
            .verify_original_backend()
            .map_err(snapshot_storage_error)?
            == rustok_storage::StorageKind::S3
        {
            crate::data_snapshot_version_history::ensure_cutover_on(&transaction).await?;
        }
        let observed_at =
            load_restore_cleanup_absence_on(&transaction, &request.restore, &authorization)
                .await?
                .ok_or(ArtifactDataError::RestorePrecondition)?;
        authorizer
            .authorize_cleanup_on(
                &transaction,
                &request,
                &self.storage,
                &authorization.preflight,
                &keys,
                &evidence,
            )
            .await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;

        // No deletes here and no DB locks during provider requests. An
        // unexpected reappearance blocks finalization. Native Local unlinks
        // are not fsynced by the object-store adapter: explicitly sync the
        // surviving ancestor chain before the terminal owner transaction.
        let paths: Vec<_> = keys.iter().map(|key| Path::from(key.as_str())).collect();
        if self.storage.kind == rustok_storage::StorageKind::Local && !paths.is_empty() {
            self.storage
                .sync_local_cleanup_absence(&paths)
                .await
                .map_err(snapshot_storage_error)?;
        }
        for path in &paths {
            crate::collection_absence::confirm_absence(&self.storage, path)
                .await
                .map_err(snapshot_storage_error)?;
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, &request).await?;
        if let Some(receipt) = load_restore_cleanup_finalization_on(
            &transaction,
            &request,
            &evidence,
            &completion_digest,
            &restore_digest,
            &cancel_digest,
        )
        .await?
        {
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(receipt);
        }
        let (current, current_keys) = self
            .load_restore_cleanup_authorization_on(
                &transaction,
                &request,
                &evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        if current != authorization
            || current_keys != keys
            || load_restore_cleanup_absence_on(&transaction, &request.restore, &current).await?
                != Some(observed_at)
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        authorizer
            .authorize_cleanup_on(
                &transaction,
                &request,
                &self.storage,
                &current.preflight,
                &keys,
                &evidence,
            )
            .await?;
        ensure_restore_deletes_settled(&transaction, &request.restore).await?;
        ensure_restore_versions_settled(&transaction, &request.restore).await?;
        authorizer
            .authorize_finalization_on(
                &transaction,
                &request,
                &self.storage,
                &ArtifactDataRestoreCleanupAbsence {
                    authorization: current,
                    observed_at,
                },
                &keys,
                &completion_digest,
            )
            .await?;

        let restore = &request.restore;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&restore.target, backend)?;
        values.extend([
            backend.uuid_value(restore.context.idempotency_key),
            backend.uuid_value(restore.snapshot_id),
            restore_digest.clone().into(),
            backend.uuid_value(request.context.idempotency_key),
            cancel_digest.clone().into(),
            completion_digest.clone().into(),
        ]);
        // Keep the original drain actor/trace/reason, not a retry's metadata.
        // The database trigger releases only this hold and preserves the
        // original drain time in the immutable authorization.
        let inserted = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO module_artifact_data_restore_cancellations
                (tenant_id,data_owner_id,namespace_instance_id,restore_id,snapshot_id,
                 restore_request_digest,cancel_id,cancel_request_digest,actor_id,trace_id,
                 correlation_id,reason,cancelled_at,cleanup_completion_digest)
                SELECT tenant_id,data_owner_id,namespace_instance_id,holder_id,snapshot_id,
                    request_digest,drain_cancel_id,drain_request_digest,drain_actor_id,
                    drain_trace_id,drain_correlation_id,drain_reason,{},{}
                FROM module_artifact_data_snapshot_holds
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                    AND holder_kind='restore' AND holder_id={} AND snapshot_id={} AND request_digest={}
                    AND drain_cancel_id={} AND drain_request_digest={} AND released_at IS NULL",
                backend.lease_now_sql(),mark(9),mark(1),mark(2),mark(3),mark(4),
                mark(5),mark(6),mark(7),mark(8)),
            values,
        )).await.map_err(snapshot_storage_error)?;
        if inserted.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let receipt = load_restore_cleanup_finalization_on(
            &transaction,
            &request,
            &evidence,
            &completion_digest,
            &restore_digest,
            &cancel_digest,
        )
        .await?
        .ok_or(ArtifactDataError::SnapshotIntegrity)?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(receipt)
    }

    /// Atomically consume the complete sealed offline inventory. Exact replay
    /// requires fresh authorization. Import never grants provider authority
    /// or establishes terminal effect evidence.
    pub async fn import_restore_version_history(
        &self,
        request: crate::ArtifactDataRestoreVersionHistoryImport,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<(), ArtifactDataError> {
        let prepared = crate::data_snapshot_version_history::prepare(&request)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        authorizer
            .authorize_version_history_import_on(&transaction, &request)
            .await?;
        crate::data_snapshot_version_history::persist_on(&transaction, prepared).await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(())
    }

    /// Offline owner broker: bind the actual reviewed plan and pinned
    /// executor before committing single-use admission. Only this broker
    /// calls the concrete adapter, once, after a successful commit.
    /// The returned observation is not settlement or finalization authority.
    pub async fn execute_restore_version_attempt(
        &self,
        request: ArtifactDataRestoreCancelRequest,
        evidence: ArtifactDataRestoreCleanupEvidence,
        attempt: ArtifactDataRestoreVersionAttempt,
        executor: crate::AwsRestoreVersionExecutor,
        issuer: crate::AwsStsRestoreVersionIssuer,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<crate::AwsRestoreVersionExecution, ArtifactDataError> {
        executor.verify_request(&request, &evidence, &attempt)?;
        executor.verify_installation().await?;
        issuer.verify_fence_plan(&attempt, executor.raw_plan())?;
        let issuance_digest = issuer.request_digest(&attempt)?;
        let identity = self
            .reserve_restore_version_attempt(
                request,
                evidence,
                attempt,
                &executor,
                &issuer,
                &issuance_digest,
                authorizer,
            )
            .await?;
        // The concrete issuer is consumed. No public resume/issuance entry
        // point, and no arbitrary callback can return pre-issued credentials.
        let (cleanup_id, issuer_id) = issuer.principal_identity_digests()?;
        let credential = issuer.issue_once(&identity, &issuance_digest).await?;
        // Recheck both immutable roles before handing a returned session to
        // the executor. A denied session leaves the attempt unresolved.
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let backend =
            SupportedBackend::new(tx.get_database_backend()).map_err(snapshot_storage_error)?;
        crate::storage_cutover::principal_purpose::bind_restore_pair_on(
            &tx,
            backend,
            &cleanup_id,
            &issuer_id,
        )
        .await
        .map_err(snapshot_storage_error)?;
        tx.commit().await.map_err(snapshot_storage_error)?;
        executor.execute_once(identity, credential).await
    }

    /// Private single-use admission. Commit must succeed before dispatch.
    /// A duplicate never returns fresh dispatch permission.
    async fn reserve_restore_version_attempt(
        &self,
        request: ArtifactDataRestoreCancelRequest,
        evidence: ArtifactDataRestoreCleanupEvidence,
        attempt: ArtifactDataRestoreVersionAttempt,
        executor: &crate::AwsRestoreVersionExecutor,
        issuer: &crate::AwsStsRestoreVersionIssuer,
        issuance_digest: &str,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<ArtifactDataRestoreVersionIdentity, ArtifactDataError> {
        validate_restore_version_attempt(&request.restore.target, &attempt)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let absence = self
            .lock_version_cleanup_on(&transaction, &request, &evidence, authorizer)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        // A historical filename hash consumes the physical version even
        // when its original JSON body is empty or partial.
        crate::data_snapshot_version_history::ensure_new_identity_on(&transaction, &attempt)
            .await?;
        // Serializes the whole restore inventory, not merely this version.
        ensure_restore_versions_settled(&transaction, &request.restore).await?;
        let keys = self
            .load_version_keys_on(&transaction, &request.restore)
            .await?;
        executor.verify_keys(&keys)?;
        if !keys.contains(&attempt.storage_key) {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        authorizer
            .authorize_version_attempt_on(
                &transaction,
                &self.storage,
                &request.restore.target,
                &absence,
                &attempt,
                executor.installation(),
                executor.raw_plan(),
            )
            .await?;
        authorizer
            .authorize_version_issuer_on(
                &transaction,
                &request.restore.target,
                &attempt,
                issuer,
                issuance_digest,
            )
            .await?;
        // Global purpose claims commit together with the physical admission.
        // Neither another tenant nor a later restore may repurpose a role.
        let (cleanup_id, issuer_id) = issuer.principal_identity_digests()?;
        crate::storage_cutover::principal_purpose::bind_restore_pair_on(
            &transaction,
            backend,
            &cleanup_id,
            &issuer_id,
        )
        .await
        .map_err(snapshot_storage_error)?;
        let mut values = scope_values(&request.restore.target, backend)?;
        values.extend([
            backend.uuid_value(request.restore.context.idempotency_key),
            backend.uuid_value(attempt.attempt_id),
            backend.uuid_value(attempt.executor_id),
            attempt.bucket_owner.clone().into(),
            attempt.bucket.clone().into(),
            attempt.region.clone().into(),
            attempt.storage_key.clone().into(),
            attempt.version_id.clone().into(),
            attempt.delete_marker.into(),
            attempt.plan_digest.clone().into(),
            attempt.fence_digest.clone().into(),
            attempt.deployment_digest.clone().into(),
        ]);
        let placeholders = (1..=values.len()).map(mark).collect::<Vec<_>>().join(", ");
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_restore_version_attempts
                (tenant_id,data_owner_id,namespace_instance_id,restore_id,attempt_id,executor_id,
                 bucket_owner,bucket,region,storage_key,version_id,delete_marker,
                 plan_digest,fence_digest,deployment_digest,started_at)
                VALUES ({placeholders},{})",
                    backend.lease_now_sql()
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if inserted.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        // Bind the reviewed STS request in the same transaction as physical
        // admission. No remote issuance can precede this permanent record.
        let bound = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_restore_version_issuances
                (attempt_id,tenant_id,issuance_digest,recorded_at) VALUES ({},{},{},{})",
                    mark(1),
                    mark(2),
                    mark(3),
                    backend.lease_now_sql()
                ),
                vec![
                    backend.uuid_value(attempt.attempt_id),
                    backend.uuid_value(request.restore.target.tenant_id),
                    issuance_digest.to_owned().into(),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if bound.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let row =
            load_restore_version_attempt_on(&transaction, &request.restore, attempt.attempt_id)
                .await?;
        if restore_version_attempt_from_row(&row, backend)? != attempt {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let identity = ArtifactDataRestoreVersionIdentity {
            scope: request.restore.target,
            absence,
            attempt,
            started_at: datetime_from_row(&row, "started_at", backend)?,
        };
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(identity)
    }

    /// Record independent terminal evidence, never an authorization to
    /// resend the physical version. Exact receipt replay requires the active
    /// drain and the same authenticated evidence.
    pub async fn settle_restore_version_attempt(
        &self,
        request: ArtifactDataRestoreCancelRequest,
        evidence: ArtifactDataRestoreCleanupEvidence,
        attempt_id: Uuid,
        settlement: ArtifactDataRestoreVersionSettlement,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<ArtifactDataRestoreVersionReceipt, ArtifactDataError> {
        if attempt_id.is_nil()
            || settlement.evidence_id.is_nil()
            || settlement.attestor_id.is_nil()
            || settlement.evidence_id == evidence.evidence_id
            || settlement.evidence_digest == evidence.evidence_digest
            || !crate::installation::valid_digest(&settlement.evidence_digest)
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let absence = self
            .lock_version_cleanup_on(&transaction, &request, &evidence, authorizer)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let row =
            load_restore_version_attempt_on(&transaction, &request.restore, attempt_id).await?;
        let attempt = restore_version_attempt_from_row(&row, backend)?;
        validate_restore_version_attempt(&request.restore.target, &attempt)?;
        if !self
            .load_version_keys_on(&transaction, &request.restore)
            .await?
            .contains(&attempt.storage_key)
            || settlement.attestor_id == attempt.executor_id
            || [
                attempt.plan_digest.as_str(),
                attempt.fence_digest.as_str(),
                attempt.deployment_digest.as_str(),
            ]
            .contains(&settlement.evidence_digest.as_str())
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let identity = ArtifactDataRestoreVersionIdentity {
            scope: request.restore.target.clone(),
            absence,
            attempt,
            started_at: datetime_from_row(&row, "started_at", backend)?,
        };
        authorizer
            .authorize_version_settlement_on(&transaction, &self.storage, &identity, &settlement)
            .await?;
        let recorded_at = if row
            .try_get::<bool>("", "settled")
            .map_err(snapshot_storage_error)?
        {
            verify_version_settlement_row(&row, backend, &settlement)?
        } else {
            let mark = |n| backend.placeholder(n);
            let mut values = scope_values(&request.restore.target, backend)?;
            values.extend([
                backend.uuid_value(request.restore.context.idempotency_key),
                backend.uuid_value(attempt_id),
                backend.uuid_value(settlement.evidence_id),
                settlement.evidence_digest.clone().into(),
                backend.uuid_value(settlement.attestor_id),
            ]);
            let updated = transaction.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE module_artifact_data_restore_version_attempts SET settled_at={},
                    settlement_evidence_id={},settlement_evidence_digest={},settlement_attestor_id={}
                    WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                      AND restore_id={} AND attempt_id={} AND settled_at IS NULL",
                    backend.lease_now_sql(),mark(6),mark(7),mark(8),mark(1),mark(2),mark(3),mark(4),mark(5)),
                values,
            )).await.map_err(snapshot_storage_error)?;
            if updated.rows_affected() != 1 {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            let saved =
                load_restore_version_attempt_on(&transaction, &request.restore, attempt_id).await?;
            if restore_version_attempt_from_row(&saved, backend)? != identity.attempt
                || datetime_from_row(&saved, "started_at", backend)? != identity.started_at
            {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            verify_version_settlement_row(&saved, backend, &settlement)?
        };
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(ArtifactDataRestoreVersionReceipt {
            identity,
            settlement,
            recorded_at,
        })
    }

    async fn lock_version_cleanup_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactDataRestoreCancelRequest,
        evidence: &ArtifactDataRestoreCleanupEvidence,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<ArtifactDataRestoreCleanupAbsence, ArtifactDataError> {
        if self
            .storage
            .verify_original_backend()
            .map_err(snapshot_storage_error)?
            != rustok_storage::StorageKind::S3
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(transaction, request).await?;
        let (authorization, keys) = self
            .load_restore_cleanup_authorization_on(
                transaction,
                request,
                evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        ensure_restore_deletes_settled(transaction, &request.restore).await?;
        let observed_at =
            load_restore_cleanup_absence_on(transaction, &request.restore, &authorization)
                .await?
                .ok_or(ArtifactDataError::RestorePrecondition)?;
        authorizer
            .authorize_cleanup_on(
                transaction,
                request,
                &self.storage,
                &authorization.preflight,
                &keys,
                evidence,
            )
            .await?;
        Ok(ArtifactDataRestoreCleanupAbsence {
            authorization,
            observed_at,
        })
    }

    async fn load_version_keys_on(
        &self,
        transaction: &DatabaseTransaction,
        restore: &ArtifactDataRestoreRequest,
    ) -> Result<Vec<String>, ArtifactDataError> {
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        let row = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT target_keys_json FROM module_artifact_data_restore_cleanup_authorizations
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} AND restore_id={}",
                mark(1),mark(2),mark(3),mark(4)),
            values,
        )).await.map_err(snapshot_storage_error)?.ok_or(ArtifactDataError::SnapshotIntegrity)?;
        let keys: Vec<String> = serde_json::from_str(
            &row.try_get::<String>("", "target_keys_json")
                .map_err(snapshot_storage_error)?,
        )
        .map_err(snapshot_storage_error)?;
        Ok(keys)
    }

    /// Settle an uncertain logical DELETE with independent terminal-effect
    /// evidence. Exact replay is read-only while the drain remains active.
    /// This never dispatches provider I/O or records a provider return.
    pub async fn reconcile_restore_delete(
        &self,
        request: ArtifactDataRestoreCancelRequest,
        evidence: ArtifactDataRestoreCleanupEvidence,
        attestation: ArtifactDataRestoreDeleteReconciliation,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<ArtifactDataRestoreDeleteReconciliationReceipt, ArtifactDataError> {
        if attestation.evidence_id.is_nil()
            || attestation.attestor_id.is_nil()
            || attestation.evidence_id == evidence.evidence_id
            || attestation.evidence_digest == evidence.evidence_digest
            || !crate::installation::valid_digest(&attestation.evidence_digest)
            || !canonical_restore_cleanup_key(&request.restore.target, &attestation.storage_key)
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, &request).await?;
        let (authorization, keys) = self
            .load_restore_cleanup_authorization_on(
                &transaction,
                &request,
                &evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        if !keys.contains(&attestation.storage_key) {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        authorizer
            .authorize_cleanup_on(
                &transaction,
                &request,
                &self.storage,
                &authorization.preflight,
                &keys,
                &evidence,
            )
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&request.restore.target, backend)?;
        values.extend([
            backend.uuid_value(request.restore.context.idempotency_key),
            attestation.storage_key.clone().into(),
        ]);
        let predicate = format!(
            "tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
            AND restore_id={} AND storage_key={}",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5)
        );
        let select = format!("SELECT *, returned_at IS NOT NULL AS returned,
            reconciled_at IS NOT NULL AS reconciled FROM module_artifact_data_restore_delete_effects WHERE {predicate}");
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                select.clone(),
                values.clone(),
            ))
            .await
            .map_err(snapshot_storage_error)?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        let identity = ArtifactDataRestoreDeleteIdentity {
            scope: request.restore.target.clone(),
            authorization,
            storage_key: attestation.storage_key.clone(),
            started_at: datetime_from_row(&row, "started_at", backend)?,
        };
        authorizer
            .authorize_delete_reconciliation_on(
                &transaction,
                &self.storage,
                &identity,
                &attestation,
            )
            .await?;
        if row
            .try_get::<bool>("", "returned")
            .map_err(snapshot_storage_error)?
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let recorded_at = if row
            .try_get::<bool>("", "reconciled")
            .map_err(snapshot_storage_error)?
        {
            if uuid_from_row(&row, "reconciliation_evidence_id", backend)?
                != attestation.evidence_id
                || uuid_from_row(&row, "reconciliation_attestor_id", backend)?
                    != attestation.attestor_id
                || row
                    .try_get::<String>("", "reconciliation_evidence_digest")
                    .map_err(snapshot_storage_error)?
                    != attestation.evidence_digest
            {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            datetime_from_row(&row, "reconciled_at", backend)?
        } else {
            if load_restore_cleanup_absence_on(
                &transaction,
                &request.restore,
                &identity.authorization,
            )
            .await?
            .is_some()
            {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            let mut update = values.clone();
            update.extend([
                backend.uuid_value(attestation.evidence_id),
                attestation.evidence_digest.clone().into(),
                backend.uuid_value(attestation.attestor_id),
            ]);
            let result = transaction.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE module_artifact_data_restore_delete_effects SET reconciled_at={},
                    reconciliation_evidence_id={},reconciliation_evidence_digest={},reconciliation_attestor_id={}
                    WHERE {predicate} AND returned_at IS NULL AND reconciled_at IS NULL",
                    backend.lease_now_sql(),mark(6),mark(7),mark(8)),
                update,
            )).await.map_err(snapshot_storage_error)?;
            if result.rows_affected() != 1 {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            let saved = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    select,
                    values,
                ))
                .await
                .map_err(snapshot_storage_error)?
                .ok_or(ArtifactDataError::SnapshotIntegrity)?;
            if uuid_from_row(&saved, "reconciliation_evidence_id", backend)?
                != attestation.evidence_id
                || uuid_from_row(&saved, "reconciliation_attestor_id", backend)?
                    != attestation.attestor_id
                || saved
                    .try_get::<String>("", "reconciliation_evidence_digest")
                    .map_err(snapshot_storage_error)?
                    != attestation.evidence_digest
                || saved
                    .try_get::<bool>("", "returned")
                    .map_err(snapshot_storage_error)?
                || datetime_from_row(&saved, "started_at", backend)? != identity.started_at
            {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            datetime_from_row(&saved, "reconciled_at", backend)?
        };
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(ArtifactDataRestoreDeleteReconciliationReceipt {
            identity,
            attestation,
            recorded_at,
        })
    }

    // Reacquire the canonical target/source/hold fence before reserving a
    // dispatch and before settling its return. No transaction spans I/O.
    async fn reserve_restore_delete(
        &self,
        request: &ArtifactDataRestoreCancelRequest,
        evidence: &ArtifactDataRestoreCleanupEvidence,
        authorization: &ArtifactDataRestoreCleanupAuthorization,
        keys: &[String],
        key: &str,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<(), ArtifactDataError> {
        self.record_restore_delete(
            request,
            evidence,
            authorization,
            keys,
            key,
            authorizer,
            false,
        )
        .await
    }

    async fn settle_restore_delete(
        &self,
        request: &ArtifactDataRestoreCancelRequest,
        evidence: &ArtifactDataRestoreCleanupEvidence,
        authorization: &ArtifactDataRestoreCleanupAuthorization,
        keys: &[String],
        key: &str,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
    ) -> Result<(), ArtifactDataError> {
        self.record_restore_delete(
            request,
            evidence,
            authorization,
            keys,
            key,
            authorizer,
            true,
        )
        .await
    }

    async fn record_restore_delete(
        &self,
        request: &ArtifactDataRestoreCancelRequest,
        evidence: &ArtifactDataRestoreCleanupEvidence,
        authorization: &ArtifactDataRestoreCleanupAuthorization,
        keys: &[String],
        key: &str,
        authorizer: &dyn ArtifactDataRestoreCleanupAuthorizer,
        returned: bool,
    ) -> Result<(), ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        let (restore_digest, cancel_digest) =
            self.lock_restore_cleanup_on(&transaction, request).await?;
        let (current, current_keys) = self
            .load_restore_cleanup_authorization_on(
                &transaction,
                request,
                evidence,
                &restore_digest,
                &cancel_digest,
            )
            .await?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        if &current != authorization
            || current_keys.as_slice() != keys
            || !keys.iter().any(|candidate| candidate == key)
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        authorizer
            .authorize_cleanup_on(
                &transaction,
                request,
                &self.storage,
                &current.preflight,
                keys,
                evidence,
            )
            .await?;
        if load_restore_cleanup_absence_on(&transaction, &request.restore, &current)
            .await?
            .is_some()
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&request.restore.target, backend)?;
        values.extend([
            backend.uuid_value(request.restore.context.idempotency_key),
            key.to_owned().into(),
        ]);
        let predicate = format!(
            "tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
            AND restore_id={} AND storage_key={}",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5)
        );
        let sql = if returned {
            format!(
                "UPDATE module_artifact_data_restore_delete_effects SET returned_at={}
                WHERE {predicate} AND returned_at IS NULL AND reconciled_at IS NULL",
                backend.lease_now_sql()
            )
        } else {
            if transaction.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM module_artifact_data_restore_delete_effects WHERE {predicate}"),
                values.clone(),
            )).await.map_err(snapshot_storage_error)?.is_some() {
                return Err(ArtifactDataError::RestorePrecondition);
            }
            let placeholders = (1..=values.len()).map(mark).collect::<Vec<_>>().join(", ");
            format!(
                "INSERT INTO module_artifact_data_restore_delete_effects
                (tenant_id,data_owner_id,namespace_instance_id,restore_id,storage_key,started_at)
                VALUES ({placeholders},{})",
                backend.lease_now_sql()
            )
        };
        let result = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if result.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(())
    }

    // Shared exact decision reader; execution must never synthesize a
    // missing authorization or accept caller-supplied storage keys.
    async fn load_restore_cleanup_authorization_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactDataRestoreCancelRequest,
        evidence: &ArtifactDataRestoreCleanupEvidence,
        restore_digest: &str,
        cancel_digest: &str,
    ) -> Result<Option<(ArtifactDataRestoreCleanupAuthorization, Vec<String>)>, ArtifactDataError>
    {
        let restore = &request.restore;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        let existing = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT * FROM module_artifact_data_restore_cleanup_authorizations
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} AND restore_id={}",
                mark(1),mark(2),mark(3),mark(4)),
            values.clone(),
        )).await.map_err(snapshot_storage_error)?;
        if let Some(row) = existing {
            if uuid_from_row(&row, "snapshot_id", backend)? != restore.snapshot_id
                || uuid_from_row(&row, "cancel_id", backend)? != request.context.idempotency_key
                || row
                    .try_get::<String>("", "restore_request_digest")
                    .map_err(snapshot_storage_error)?
                    != restore_digest
                || row
                    .try_get::<String>("", "cancel_request_digest")
                    .map_err(snapshot_storage_error)?
                    != cancel_digest
                || uuid_from_row(&row, "evidence_id", backend)? != evidence.evidence_id
                || row
                    .try_get::<String>("", "evidence_digest")
                    .map_err(snapshot_storage_error)?
                    != evidence.evidence_digest
                || row
                    .try_get::<String>("", "inventory_digest")
                    .map_err(snapshot_storage_error)?
                    != evidence.inventory_digest
            {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            let preflight = ArtifactDataRestoreCleanupPreflight {
                drain: ArtifactDataRestoreDrain {
                    snapshot_id: restore.snapshot_id,
                    restore_id: restore.context.idempotency_key,
                    cancel_id: request.context.idempotency_key,
                    started_at: datetime_from_row(&row, "drain_started_at", backend)?,
                },
                reserved_objects: nonnegative_u64(&row, "reserved_objects")?,
                inventory_digest: evidence.inventory_digest.clone(),
            };
            let target_keys: Vec<String> = serde_json::from_str(
                &row.try_get::<String>("", "target_keys_json")
                    .map_err(snapshot_storage_error)?,
            )
            .map_err(snapshot_storage_error)?;
            if target_keys.len() > MAX_SNAPSHOT_OBJECTS
                || target_keys.len() as u64 != preflight.reserved_objects
                || target_keys
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != target_keys.len()
                || target_keys
                    .iter()
                    .any(|key| !canonical_restore_cleanup_key(&restore.target, key))
            {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            // Re-derive the exact inventory from immutable intents and the
            // manifest; the recorded JSON is a decision snapshot, not a new
            // authority for a different key list.
            let (current, current_keys) = self
                .inspect_restore_cleanup_on(
                    transaction,
                    request,
                    restore_digest,
                    cancel_digest,
                    true,
                )
                .await?;
            if current != preflight || current_keys != target_keys {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            let receipt = ArtifactDataRestoreCleanupAuthorization {
                preflight,
                evidence: evidence.clone(),
                authorized_at: datetime_from_row(&row, "authorized_at", backend)?,
            };
            return Ok(Some((receipt, target_keys)));
        }
        Ok(None)
    }

    async fn lock_restore_cleanup_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactDataRestoreCancelRequest,
    ) -> Result<(String, String), ArtifactDataError> {
        self.storage
            .verify_original_backend()
            .map_err(snapshot_storage_error)?;
        let restore = &request.restore;
        validate_restore_request(restore)?;
        let tenant_id = restore.target.tenant_id;
        if !valid_command_context(tenant_id, &request.context)
            || !valid_reason(&request.reason)
            || request.context.idempotency_key == restore.context.idempotency_key
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let restore_digest =
            crate::idempotency::semantic_request_digest(restore).map_err(snapshot_storage_error)?;
        let cancel_digest = digest_json(&serde_json::json!({
            "restore_id": restore.context.idempotency_key,
            "restore_digest": restore_digest,
            "actor_id": request.context.actor_id,
        }))?;
        configure_tenant_scope(transaction, tenant_id).await?;
        if !lock_restore_target_identity(transaction, restore).await? {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        self.authorizer
            .authorize_cancel_restore_on(transaction, request)
            .await?;
        Ok((restore_digest, cancel_digest))
    }

    async fn inspect_restore_cleanup_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &ArtifactDataRestoreCancelRequest,
        restore_digest: &str,
        cancel_digest: &str,
        abandoned: bool,
    ) -> Result<(ArtifactDataRestoreCleanupPreflight, Vec<String>), ArtifactDataError> {
        let restore = &request.restore;
        let tenant_id = restore.target.tenant_id;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        // Preserve target -> source -> hold lock order.
        let snapshot_row = lock_snapshot(transaction, tenant_id, restore.snapshot_id).await?;
        if snapshot_row
            .try_get::<String>("", "status")
            .map_err(snapshot_storage_error)?
            != "ready"
            || find_restore_operation_in(transaction, restore, restore_digest)
                .await?
                .is_some()
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let snapshot = snapshot_from_row(&snapshot_row, backend)?;
        if snapshot.scope.data_owner_id != restore.target.data_owner_id
            || snapshot.scope.data_contract_digest != restore.target.data_contract_digest
            || snapshot.scope.namespace_instance_id == restore.target.namespace_instance_id
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let mut values = scope_values(&restore.target, backend)?;
        values.push(backend.uuid_value(restore.context.idempotency_key));
        let lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE"
        } else {
            ""
        };
        let hold = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT * FROM module_artifact_data_snapshot_holds
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                  AND holder_kind='restore' AND holder_id={} AND released_at IS NULL{lock}",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4)
                ),
                values.clone(),
            ))
            .await
            .map_err(snapshot_storage_error)?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        if backend
            .optional_uuid_from_row(&hold, "drain_cancel_id")
            .map_err(snapshot_storage_error)?
            != Some(request.context.idempotency_key)
            || uuid_from_row(&hold, "snapshot_id", backend)? != restore.snapshot_id
            || hold
                .try_get::<String>("", "request_digest")
                .map_err(snapshot_storage_error)?
                != restore_digest
            || hold
                .try_get::<String>("", "drain_request_digest")
                .map_err(snapshot_storage_error)?
                != cancel_digest
        {
            return Err(ArtifactDataError::IdempotencyConflict);
        }
        let drain = ArtifactDataRestoreDrain {
            snapshot_id: restore.snapshot_id,
            restore_id: restore.context.idempotency_key,
            cancel_id: request.context.idempotency_key,
            started_at: datetime_from_row(&hold, "drain_started_at", backend)?,
        };
        let target = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT namespace_revision FROM module_artifact_data_namespaces n
                WHERE n.tenant_id={} AND n.data_owner_id={} AND n.namespace_instance_id={}
                  AND n.state='staging' AND n.purged_at IS NULL AND n.data_contract_digest={}
                  AND NOT EXISTS (SELECT 1 FROM module_artifact_data_owner_references r
                    WHERE r.tenant_id=n.tenant_id AND r.data_owner_id=n.data_owner_id
                      AND r.namespace_instance_id=n.namespace_instance_id)
                  AND NOT EXISTS (SELECT 1 FROM module_artifact_data_namespace_recovery_operations r
                    WHERE r.tenant_id=n.tenant_id AND r.data_owner_id=n.data_owner_id
                      AND r.namespace_instance_id=n.namespace_instance_id)",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4)
                ),
                {
                    let mut v = scope_values(&restore.target, backend)?;
                    v.push(restore.target.data_contract_digest.clone().into());
                    v
                },
            ))
            .await
            .map_err(snapshot_storage_error)?
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        if positive_u64(&target, "namespace_revision")? != restore.expected_namespace_revision {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        ensure_namespace_empty(transaction, &restore.target).await?;
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT i.* FROM module_artifact_data_snapshot_copy_intents i
                WHERE i.tenant_id={} AND i.data_owner_id={} AND i.namespace_instance_id={}
                  AND i.operation_id={} AND i.operation_kind='restore'
                ORDER BY i.intent_id LIMIT {}",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                    MAX_SNAPSHOT_OBJECTS + 1
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if rows.len() > MAX_SNAPSHOT_OBJECTS {
            return Err(ArtifactDataError::SnapshotLimitExceeded);
        }
        let manifest = load_manifest(transaction, tenant_id, restore.snapshot_id).await?;
        if !manifest_within_limits(&manifest)
            || digest_json(&manifest.logical())? != snapshot.manifest_digest
            || !manifest_matches_snapshot(&manifest, &snapshot)
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let mut inventory = Vec::with_capacity(rows.len());
        let mut keys = std::collections::HashSet::new();
        let mut target_keys = Vec::with_capacity(rows.len());
        for row in rows {
            let intent_id = uuid_from_row(&row, "intent_id", backend)?;
            let key: String = row
                .try_get("", "target_storage_key")
                .map_err(snapshot_storage_error)?;
            let source_key: String = row
                .try_get("", "source_storage_key")
                .map_err(snapshot_storage_error)?;
            let name: String = row
                .try_get("", "object_name")
                .map_err(snapshot_storage_error)?;
            let digest: String = row
                .try_get("", "digest_sha256")
                .map_err(snapshot_storage_error)?;
            let size = nonnegative_u64(&row, "size_bytes")?;
            let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
            if uuid_from_row(&row, "snapshot_id", backend)? != restore.snapshot_id
                || uuid_from_row(&row, "source_namespace_instance_id", backend)?
                    != snapshot.scope.namespace_instance_id
                || row
                    .try_get::<String>("", "operation_request_digest")
                    .map_err(snapshot_storage_error)?
                    != restore_digest
                || !matches!(status.as_str(), "intent" | "staging")
                || key == source_key
                || !keys.insert(key.clone())
                || !canonical_restore_cleanup_key(&restore.target, &key)
            {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            let pending = transaction.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM module_artifact_data_snapshot_put_effects
                    WHERE tenant_id={} AND intent_id={} AND returned_at IS NULL AND reconciled_at IS NULL LIMIT 1",
                    mark(1),mark(2)),
                vec![backend.uuid_value(tenant_id),backend.uuid_value(intent_id)],
            )).await.map_err(snapshot_storage_error)?;
            if pending.is_some() {
                return Err(ArtifactDataError::RestorePrecondition);
            }
            if !manifest.objects.iter().any(|o| {
                o.object.name == name
                    && o.snapshot_storage_key.as_deref() == Some(source_key.as_str())
                    && o.object.digest_sha256 == digest
                    && o.object.size_bytes == size
            }) || !matches!(private_object_key_state(transaction,tenant_id,restore.target.data_owner_id,
                    restore.target.namespace_instance_id,&key).await?,Some((ref state,terminal)) if state=="reserved" && terminal==abandoned)
            {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            // Conservatively refuse even historical references from other
            // object protocols; the matching restore intent is the sole root.
            for (table, predicate) in [
                ("module_artifact_data_objects", "storage_key"),
                ("module_artifact_data_object_operations", "storage_key"),
                ("module_artifact_data_object_upload_chunks", "storage_key"),
                ("module_artifact_data_object_gc_candidates", "storage_key"),
                (
                    "module_artifact_data_snapshot_objects",
                    "source_storage_key",
                ),
                (
                    "module_artifact_data_snapshot_objects",
                    "snapshot_storage_key",
                ),
                (
                    "module_artifact_data_object_copy_operations",
                    "source_storage_key",
                ),
                (
                    "module_artifact_data_object_copy_operations",
                    "target_storage_key",
                ),
                (
                    "module_artifact_data_snapshot_copy_intents",
                    "source_storage_key",
                ),
            ] {
                let reference = transaction
                    .query_one_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!(
                            "SELECT 1 FROM {table} WHERE tenant_id={} AND {predicate}={} LIMIT 1",
                            mark(1),
                            mark(2)
                        ),
                        vec![backend.uuid_value(tenant_id), key.clone().into()],
                    ))
                    .await
                    .map_err(snapshot_storage_error)?;
                if reference.is_some() {
                    return Err(ArtifactDataError::SnapshotIntegrity);
                }
            }
            let other_intent = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT 1 FROM module_artifact_data_snapshot_copy_intents
                    WHERE tenant_id={} AND target_storage_key={} AND intent_id<>{} LIMIT 1",
                        mark(1),
                        mark(2),
                        mark(3)
                    ),
                    vec![
                        backend.uuid_value(tenant_id),
                        key.clone().into(),
                        backend.uuid_value(intent_id),
                    ],
                ))
                .await
                .map_err(snapshot_storage_error)?;
            if other_intent.is_some() {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            target_keys.push(key.clone());
            inventory.push(serde_json::json!({
                "intent_id":intent_id,"target_storage_key":key,"source_storage_key":source_key,
                "object_name":name,"digest_sha256":digest,"size_bytes":size
            }));
        }
        let receipt = ArtifactDataRestoreCleanupPreflight {
            reserved_objects: inventory.len() as u64,
            inventory_digest: digest_json(&serde_json::json!({
                "target":restore.target,"restore_id":drain.restore_id,"cancel_id":drain.cancel_id,
                "snapshot_id":drain.snapshot_id,"restore_request_digest":restore_digest,
                "objects":inventory
            }))?,
            drain,
        };
        Ok((receipt, target_keys))
    }

    async fn stage_snapshot(
        &self,
        request: &ArtifactDataSnapshotCreateRequest,
        request_digest: &str,
    ) -> Result<Uuid, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, request.scope.tenant_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        // Serialize on the immutable namespace identity before reading the
        // operation receipt. A waiter must replay a committed request even
        // when the namespace revision or lifecycle changed in the meantime.
        let namespace = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT namespace_revision, data_contract_digest,
                            CASE WHEN purged_at IS NULL THEN 0 ELSE 1 END AS is_purged
                     FROM module_artifact_data_namespaces
                     WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}{}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    namespace_lock_clause(backend),
                ),
                scope_values(&request.scope, backend)?,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if let Some(row) = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT snapshot_id, request_digest FROM module_artifact_data_snapshots
                     WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {} AND idempotency_key = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(request.scope.tenant_id),
                    backend.uuid_value(request.scope.data_owner_id),
                    backend.uuid_value(request.scope.namespace_instance_id),
                    backend.uuid_value(request.context.idempotency_key),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?
        {
            let stored_digest: String = row
                .try_get("", "request_digest")
                .map_err(snapshot_storage_error)?;
            if stored_digest != request_digest {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            let snapshot_id = uuid_from_row(&row, "snapshot_id", backend)?;
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(snapshot_id);
        }

        // Collection removes manifest rows, not the original command identity.
        // The source namespace lock also serializes this read with collection.
        let mut values = scope_values(&request.scope, backend)?;
        values.push(backend.uuid_value(request.context.idempotency_key));
        if let Some(row) = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT create_request_digest FROM module_artifact_data_snapshot_collections
                WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                  AND create_idempotency_key={} AND completed_at IS NOT NULL",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4)
                ),
                values,
            ))
            .await
            .map_err(snapshot_storage_error)?
        {
            let stored: String = row
                .try_get("", "create_request_digest")
                .map_err(snapshot_storage_error)?;
            return Err(if stored == request_digest {
                ArtifactDataError::SnapshotPrecondition
            } else {
                ArtifactDataError::IdempotencyConflict
            });
        }

        let namespace = namespace.ok_or(ArtifactDataError::SnapshotPrecondition)?;
        let namespace_revision = positive_u64(&namespace, "namespace_revision")?;
        let is_purged: i64 = namespace
            .try_get("", "is_purged")
            .map_err(snapshot_storage_error)?;
        let contract_digest: String = namespace
            .try_get("", "data_contract_digest")
            .map_err(snapshot_storage_error)?;
        if is_purged != 0
            || namespace_revision != request.expected_namespace_revision
            || contract_digest != request.scope.data_contract_digest
        {
            return Err(ArtifactDataError::SnapshotPrecondition);
        }

        let records = query_snapshot_records(&transaction, &request.scope).await?;
        let objects = query_source_objects(&transaction, &request.scope).await?;
        let indexes = query_snapshot_indexes(&transaction, &request.scope).await?;
        let index_contract = query_index_contract(&transaction, &request.scope).await?;
        if records.len() > MAX_SNAPSHOT_RECORDS
            || objects.len() > MAX_SNAPSHOT_OBJECTS
            || indexes.len() > MAX_SNAPSHOT_INDEX_ROWS
        {
            return Err(ArtifactDataError::SnapshotLimitExceeded);
        }
        let total_object_bytes = objects.iter().try_fold(0_u64, |total, object| {
            total
                .checked_add(object.object.size_bytes)
                .filter(|total| *total <= MAX_SNAPSHOT_OBJECT_BYTES)
                .ok_or(ArtifactDataError::SnapshotLimitExceeded)
        })?;
        let snapshot_id = self.infrastructure.new_id();
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_snapshots
                     (snapshot_id, tenant_id, data_owner_id, namespace_instance_id, policy_revision,
                      source_namespace_revision, status, retention_revision, request_digest, manifest_digest, actor_id,
                      trace_id, correlation_id, reason, idempotency_key, structured_record_count, object_count,
                      total_object_bytes, retain_until, legal_hold, created_at, ready_at)
                     VALUES ({}, {}, {}, {}, {}, {}, 'staging', 1, {}, NULL, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, NULL)
                     ON CONFLICT (tenant_id, data_owner_id, namespace_instance_id, idempotency_key) DO NOTHING",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                    backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
                    backend.placeholder(7), backend.placeholder(8), backend.placeholder(9),
                    backend.placeholder(10), backend.placeholder(11), backend.placeholder(12),
                    backend.placeholder(13), backend.placeholder(14), backend.placeholder(15),
                    backend.placeholder(16), backend.placeholder(17),
                    backend.now_sql(),
                ),
                vec![
                    backend.uuid_value(snapshot_id),
                    backend.uuid_value(request.scope.tenant_id),
                    backend.uuid_value(request.scope.data_owner_id),
                    backend.uuid_value(request.scope.namespace_instance_id),
                    revision_value(request.scope.policy_revision)?,
                    revision_value(namespace_revision)?,
                    request_digest.to_owned().into(),
                    backend.uuid_value(request.context.actor_id),
                    request.context.trace_id.clone().into(),
                    backend.uuid_value(request.context.correlation_id),
                    request.reason.clone().into(),
                    backend.uuid_value(request.context.idempotency_key),
                    revision_value(records.len() as u64)?,
                    revision_value(objects.len() as u64)?,
                    revision_value(total_object_bytes)?,
                    backend.datetime_value(request.retain_until),
                    request.legal_hold.into(),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if inserted.rows_affected() == 0 {
            let row = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT snapshot_id, request_digest FROM module_artifact_data_snapshots
                         WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {} AND idempotency_key = {}",
                        backend.placeholder(1), backend.placeholder(2),
                        backend.placeholder(3), backend.placeholder(4),
                    ),
                    vec![
                        backend.uuid_value(request.scope.tenant_id),
                        backend.uuid_value(request.scope.data_owner_id),
                        backend.uuid_value(request.scope.namespace_instance_id),
                        backend.uuid_value(request.context.idempotency_key),
                    ],
                ))
                .await
                .map_err(snapshot_storage_error)?
                .ok_or(ArtifactDataError::IdempotencyConflict)?;
            let stored_digest: String = row
                .try_get("", "request_digest")
                .map_err(snapshot_storage_error)?;
            if stored_digest != request_digest {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            let existing_snapshot_id = uuid_from_row(&row, "snapshot_id", backend)?;
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(existing_snapshot_id);
        }
        persist_snapshot_rows(
            &transaction,
            request.scope.tenant_id,
            snapshot_id,
            &records,
            &objects,
            &indexes,
            index_contract.as_deref(),
        )
        .await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(snapshot_id)
    }

    async fn copy_snapshot_objects(
        &self,
        tenant_id: Uuid,
        snapshot_id: Uuid,
    ) -> Result<(), ArtifactDataError> {
        let transaction = self.db.begin().await.map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        let row = lock_snapshot(&transaction, tenant_id, snapshot_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let scope = snapshot_scope_from_row(&row, backend)?;
        let request_digest: String = row
            .try_get("", "request_digest")
            .map_err(snapshot_storage_error)?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        let objects = self.load_snapshot_objects(tenant_id, snapshot_id).await?;
        if objects.len() > MAX_SNAPSHOT_OBJECTS {
            return Err(ArtifactDataError::SnapshotLimitExceeded);
        }
        for object in objects {
            let candidate = ObjectKey::chronological(
                "module-artifact-data-snapshot",
                ObjectZone::Objects,
                ObjectScope::Namespace {
                    tenant_id,
                    owner_id: scope.data_owner_id,
                    instance_id: scope.namespace_instance_id,
                },
                self.infrastructure.now(),
                self.infrastructure.new_id(),
                "snapshot",
            )
            .map_err(snapshot_storage_error)?
            .to_string();
            let intent = self
                .publish_reserved_copy(
                    SnapshotCopyRequest {
                        scope: &scope,
                        source_scope: &scope,
                        snapshot_id,
                        operation_id: snapshot_id,
                        operation_kind: SnapshotCopyKind::Snapshot,
                        operation_request_digest: &request_digest,
                        object: &object.object,
                        source_storage_key: &object.source_storage_key,
                    },
                    &candidate,
                )
                .await?;
            let transaction = self.db.begin().await.map_err(snapshot_storage_error)?;
            configure_tenant_scope(&transaction, tenant_id).await?;
            let backend = SupportedBackend::new(transaction.get_database_backend())
                .map_err(snapshot_storage_error)?;
            let row = lock_snapshot(&transaction, tenant_id, snapshot_id).await?;
            let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
            if !matches!(status.as_str(), "staging" | "ready") {
                return Err(ArtifactDataError::SnapshotPrecondition);
            }
            let linked = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "UPDATE module_artifact_data_snapshot_objects SET snapshot_storage_key = {}
                 WHERE tenant_id = {} AND snapshot_id = {} AND object_name = {}
                 AND (snapshot_storage_key IS NULL OR snapshot_storage_key = {})",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                        backend.placeholder(4),
                        backend.placeholder(5),
                    ),
                    vec![
                        intent.target_storage_key.clone().into(),
                        backend.uuid_value(tenant_id),
                        backend.uuid_value(snapshot_id),
                        object.object.name.into(),
                        intent.target_storage_key.clone().into(),
                    ],
                ))
                .await
                .map_err(snapshot_storage_error)?;
            if linked.rows_affected() != 1 {
                return Err(ArtifactDataError::SnapshotPrecondition);
            }
            mark_copy_intent_committed_on(&transaction, &intent)
                .await
                .map_err(snapshot_storage_error)?;
            transaction.commit().await.map_err(snapshot_storage_error)?;
        }
        Ok(())
    }

    async fn publish_reserved_copy(
        &self,
        request: SnapshotCopyRequest<'_>,
        candidate: &str,
    ) -> Result<SnapshotCopyIntent, ArtifactDataError> {
        let service = ArtifactDataSnapshotIntentService::new(self.db.clone(), self.storage.clone());
        let source = request.source_storage_key.to_owned();
        let object = request.object.clone();
        let intent = service
            .reserve_intent(request, candidate)
            .await
            .map_err(snapshot_storage_error)?;
        let transaction = self.db.begin().await.map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, intent.tenant_id).await?;
        let allocation = private_object_key_state(
            &transaction,
            intent.tenant_id,
            intent.data_owner_id,
            intent.namespace_instance_id,
            &intent.target_storage_key,
        )
        .await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        let Some((allocation_state, retired)) = allocation else {
            return Err(ArtifactDataError::SnapshotIntegrity);
        };
        if retired || !matches!(allocation_state.as_str(), "reserved" | "published") {
            return Err(ArtifactDataError::SnapshotPrecondition);
        }
        match self
            .storage
            .objects
            .head(&Path::from(intent.target_storage_key.as_str()))
            .await
        {
            Ok(_) => {
                service
                    .record_staging_receipt(&intent)
                    .await
                    .map_err(snapshot_storage_error)?;
                return Ok(intent);
            }
            Err(object_store::Error::NotFound { .. }) if allocation_state == "reserved" => {}
            Err(object_store::Error::NotFound { .. }) => {
                // A published identity is immutable. Never recreate bytes at
                // the same key after they disappear from object storage.
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            Err(error) => return Err(snapshot_storage_error(error)),
        }
        let bytes = read_verified_snapshot_object(
            &self.storage,
            &source,
            object.size_bytes,
            &object.digest_sha256,
        )
        .await?;
        let mut options = self.storage.put_options(&object.content_type);
        options.mode = PutMode::Create;
        let effect_id = service
            .admit_put(&intent)
            .await
            .map_err(snapshot_storage_error)?;
        let outcome = match self
            .storage
            .objects
            .put_opts(
                &Path::from(intent.target_storage_key.as_str()),
                bytes.into(),
                options,
            )
            .await
        {
            Ok(_) => "success",
            Err(object_store::Error::AlreadyExists { .. }) => "already_exists",
            Err(object_store::Error::Precondition { .. }) => "precondition",
            // Unknown provider outcomes deliberately leave the dispatch open.
            Err(error) => return Err(snapshot_storage_error(error)),
        };
        service
            .record_put_returned(&intent, effect_id, outcome)
            .await
            .map_err(snapshot_storage_error)?;
        // Re-read also after successful create: the receipt attests actual
        // durable target bytes rather than the request or put acknowledgement.
        service
            .record_staging_receipt(&intent)
            .await
            .map_err(snapshot_storage_error)?;
        Ok(intent)
    }

    async fn finalize_snapshot(
        &self,
        tenant_id: Uuid,
        snapshot_id: Uuid,
    ) -> Result<ArtifactDataSnapshot, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let row = lock_snapshot(&transaction, tenant_id, snapshot_id).await?;
        let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
        if status == "ready" {
            let snapshot = snapshot_from_row(&row, backend)?;
            let manifest = load_manifest(&transaction, tenant_id, snapshot_id).await?;
            if !manifest_within_limits(&manifest)
                || digest_json(&manifest.logical())? != snapshot.manifest_digest
                || !manifest_matches_snapshot(&manifest, &snapshot)
            {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(snapshot);
        }
        if status != "staging" {
            return Err(ArtifactDataError::SnapshotPrecondition);
        }
        ensure_snapshot_puts_settled(&transaction, tenant_id, snapshot_id).await?;
        let context = command_context_from_row(&row, tenant_id, backend)?;
        let manifest = load_manifest(&transaction, tenant_id, snapshot_id).await?;
        if !manifest_within_limits(&manifest)
            || manifest
                .objects
                .iter()
                .any(|object| object.snapshot_storage_key.is_none())
        {
            return Err(ArtifactDataError::SnapshotPrecondition);
        }
        let manifest_digest = digest_json(&manifest.logical())?;
        let staged_snapshot =
            snapshot_from_row_with_digest(&row, backend, manifest_digest.clone())?;
        if !manifest_matches_snapshot(&manifest, &staged_snapshot) {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let finalized = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_data_snapshots SET status = 'ready', manifest_digest = {}, ready_at = {}
                     WHERE tenant_id = {} AND snapshot_id = {} AND status = 'staging'",
                    backend.placeholder(1), backend.now_sql(), backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![
                    manifest_digest.clone().into(),
                    backend.uuid_value(tenant_id),
                    backend.uuid_value(snapshot_id),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if finalized.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotPrecondition);
        }
        let snapshot = staged_snapshot;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &context,
                    DomainEvent::ModuleArtifactDataSnapshotCreated {
                        snapshot_id,
                        tenant_id,
                        module_slug: snapshot.scope.module_slug.clone(),
                        data_contract_revision: snapshot.scope.data_contract_revision,
                        namespace_revision: snapshot.source_namespace_revision,
                        manifest_digest,
                        structured_records: snapshot.structured_record_count,
                        objects: snapshot.object_count,
                    },
                ),
            )
            .await
            .map_err(snapshot_storage_error)?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(snapshot)
    }

    async fn load_snapshot_objects(
        &self,
        tenant_id: Uuid,
        snapshot_id: Uuid,
    ) -> Result<Vec<SnapshotObject>, ArtifactDataError> {
        let transaction = self.db.begin().await.map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        let objects = query_stored_snapshot_objects(&transaction, tenant_id, snapshot_id).await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(objects)
    }

    async fn copy_restore_objects(
        &self,
        request: &ArtifactDataRestoreRequest,
        request_digest: &str,
        source_scope: &ArtifactDataScope,
        objects: &[SnapshotObject],
    ) -> Result<Vec<SnapshotCopyIntent>, ArtifactDataError> {
        let mut copied = Vec::with_capacity(objects.len());
        let scope = &request.target;
        for object in objects {
            let source = object
                .snapshot_storage_key
                .as_deref()
                .ok_or(ArtifactDataError::SnapshotIntegrity)?;
            let candidate = ObjectKey::chronological(
                "module-artifact-data",
                ObjectZone::Objects,
                ObjectScope::Namespace {
                    tenant_id: scope.tenant_id,
                    owner_id: scope.data_owner_id,
                    instance_id: scope.namespace_instance_id,
                },
                self.infrastructure.now(),
                self.infrastructure.new_id(),
                "restore",
            )
            .map_err(snapshot_storage_error)?
            .to_string();
            copied.push(
                self.publish_reserved_copy(
                    SnapshotCopyRequest {
                        scope,
                        source_scope,
                        snapshot_id: request.snapshot_id,
                        operation_id: request.context.idempotency_key,
                        operation_kind: SnapshotCopyKind::Restore,
                        operation_request_digest: request_digest,
                        object: &object.object,
                        source_storage_key: source,
                    },
                    &candidate,
                )
                .await?,
            );
        }
        Ok(copied)
    }

    async fn commit_restore(
        &self,
        request: &ArtifactDataRestoreRequest,
        request_digest: &str,
        snapshot: &ArtifactDataSnapshot,
        objects: &[SnapshotObject],
        copied: &[SnapshotCopyIntent],
        quota: ArtifactDataQuota,
    ) -> Result<ArtifactDataRestoreResult, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, request.target.tenant_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        if let Some(result) =
            find_restore_operation_in(&transaction, request, request_digest).await?
        {
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(result);
        }
        if let Some(result) = admit_restore_namespace(&transaction, request, request_digest).await?
        {
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(result);
        }
        ensure_namespace_empty(&transaction, &request.target).await?;
        let snapshot_row =
            lock_snapshot(&transaction, request.target.tenant_id, request.snapshot_id).await?;
        let status: String = snapshot_row
            .try_get("", "status")
            .map_err(snapshot_storage_error)?;
        let manifest_digest: Option<String> = snapshot_row
            .try_get("", "manifest_digest")
            .map_err(snapshot_storage_error)?;
        if status != "ready"
            || manifest_digest.as_deref() != Some(snapshot.manifest_digest.as_str())
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let manifest =
            load_manifest(&transaction, request.target.tenant_id, request.snapshot_id).await?;
        if !manifest_within_limits(&manifest)
            || digest_json(&manifest.logical())? != snapshot.manifest_digest
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        enforce_restore_quota(&manifest, quota)?;
        let keys: Vec<String> = copied
            .iter()
            .map(|intent| intent.target_storage_key.clone())
            .collect();
        persist_restore_rows(&transaction, &request.target, &manifest, objects, &keys).await?;
        let verified_manifest_digest = self
            .verify_restored_rows_in(
                &transaction,
                &request.target,
                &manifest,
                request.snapshot_id,
            )
            .await?;
        let namespace_revision = request
            .expected_namespace_revision
            .checked_add(1)
            .ok_or(ArtifactDataError::RestorePrecondition)?;
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_data_namespaces SET namespace_revision = {}, updated_at = {},
                       state = 'verified', verified_manifest_digest = {}
                     WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
                       AND namespace_revision = {} AND purged_at IS NULL AND state = 'staging'
                       AND verified_manifest_digest IS NULL",
                    backend.placeholder(1), backend.now_sql(), backend.placeholder(2),
                    backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
                ),
                vec![
                    revision_value(namespace_revision)?,
                    verified_manifest_digest.into(),
                    backend.uuid_value(request.target.tenant_id),
                    backend.uuid_value(request.target.data_owner_id),
                    backend.uuid_value(request.target.namespace_instance_id),
                    revision_value(request.expected_namespace_revision)?,
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if updated.rows_affected() != 1 {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let restored_records =
            u64::try_from(manifest.records.len()).map_err(snapshot_storage_error)?;
        let restored_objects =
            u64::try_from(manifest.objects.len()).map_err(snapshot_storage_error)?;
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_restore_operations
                     (tenant_id, data_owner_id, namespace_instance_id, idempotency_key, request_digest,
                      snapshot_id, expected_namespace_revision, namespace_revision, restored_records,
                      restored_objects, actor_id, trace_id, correlation_id, reason, completed_at)
                     VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                    backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
                    backend.placeholder(7), backend.placeholder(8), backend.placeholder(9),
                    backend.placeholder(10), backend.placeholder(11), backend.placeholder(12),
                    backend.placeholder(13), backend.placeholder(14),
                    backend.now_sql(),
                ),
                vec![
                    backend.uuid_value(request.target.tenant_id),
                    backend.uuid_value(request.target.data_owner_id),
                    backend.uuid_value(request.target.namespace_instance_id),
                    backend.uuid_value(request.context.idempotency_key),
                    request_digest.to_owned().into(),
                    backend.uuid_value(request.snapshot_id),
                    revision_value(request.expected_namespace_revision)?,
                    revision_value(namespace_revision)?,
                    revision_value(restored_records)?,
                    revision_value(restored_objects)?,
                    backend.uuid_value(request.context.actor_id),
                    request.context.trace_id.clone().into(),
                    backend.uuid_value(request.context.correlation_id),
                    request.reason.clone().into(),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        for intent in copied {
            mark_copy_intent_committed_on(&transaction, intent)
                .await
                .map_err(snapshot_storage_error)?;
        }
        release_restore_snapshot_hold_on(&transaction, request, request_digest).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactDataSnapshotRestored {
                        snapshot_id: request.snapshot_id,
                        tenant_id: request.target.tenant_id,
                        module_slug: request.target.module_slug.clone(),
                        data_contract_revision: request.target.data_contract_revision,
                        namespace_revision,
                        restored_records,
                        restored_objects,
                    },
                ),
            )
            .await
            .map_err(snapshot_storage_error)?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(ArtifactDataRestoreResult {
            snapshot_id: request.snapshot_id,
            namespace_revision,
            restored_records,
            restored_objects,
        })
    }

    pub(crate) async fn verify_restored_rows_in(
        &self,
        transaction: &DatabaseTransaction,
        target: &ArtifactDataScope,
        source: &StoredSnapshotManifest,
        snapshot_id: Uuid,
    ) -> Result<String, ArtifactDataError> {
        let actual = StoredSnapshotManifest {
            // Normalize only the logical source header for content comparison.
            // The retained verification fingerprint separately binds the target.
            scope: source.scope.clone(),
            source_namespace_revision: source.source_namespace_revision,
            records: query_snapshot_records(transaction, target).await?,
            objects: query_source_objects(transaction, target).await?,
            indexes: query_snapshot_indexes(transaction, target).await?,
            index_contract_digest: query_index_contract(transaction, target).await?,
        };
        if !manifest_within_limits(&actual)
            || digest_json(&actual.logical())? != digest_json(&source.logical())?
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        for object in &actual.objects {
            read_verified_snapshot_object(
                &self.storage,
                &object.source_storage_key,
                object.object.size_bytes,
                &object.object.digest_sha256,
            )
            .await?;
        }
        let physical_objects: Vec<_> = actual.objects.iter().map(|object| {
            serde_json::json!({"name": object.object.name, "storage_key": object.source_storage_key})
        }).collect();
        digest_json(&serde_json::json!({
            "snapshot_id": snapshot_id, "source_manifest_digest": digest_json(&source.logical())?,
            "target": target, "actual_manifest_digest": digest_json(&actual.logical())?,
            "physical_objects": physical_objects,
        }))
    }

    async fn find_restore_operation(
        &self,
        request: &ArtifactDataRestoreRequest,
        request_digest: &str,
    ) -> Result<Option<ArtifactDataRestoreResult>, ArtifactDataError> {
        let transaction = self.db.begin().await.map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, request.target.tenant_id).await?;
        let result = find_restore_operation_in(&transaction, request, request_digest).await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(result)
    }
}

#[derive(Clone)]
pub struct SeaOrmArtifactDataSnapshotRetentionService<A> {
    db: DatabaseConnection,
    authorizer: A,
    infrastructure: ControlPlaneInfrastructure,
}

impl<A> SeaOrmArtifactDataSnapshotRetentionService<A>
where
    A: ArtifactDataSnapshotRetentionAuthorizer,
{
    pub fn new(db: DatabaseConnection, authorizer: A) -> Self {
        let infrastructure = ControlPlaneInfrastructure::for_database(db.clone());
        Self::with_infrastructure(db, authorizer, infrastructure)
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        authorizer: A,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            authorizer,
            infrastructure,
        }
    }

    pub async fn update(
        &self,
        request: ArtifactDataSnapshotRetentionUpdateRequest,
    ) -> Result<ArtifactDataSnapshotRetention, ArtifactDataError> {
        validate_retention_update_request(&request)?;
        self.authorizer.authorize_retention_update(&request).await?;
        let request_digest = crate::idempotency::semantic_request_digest(&request)
            .map_err(snapshot_storage_error)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, request.tenant_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        if let Some(result) =
            find_retention_operation(&transaction, &request, &request_digest).await?
        {
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(result);
        }
        let row = lock_snapshot(&transaction, request.tenant_id, request.snapshot_id).await?;
        if let Some(result) =
            find_retention_operation(&transaction, &request, &request_digest).await?
        {
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(result);
        }
        let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
        let current_revision = positive_u64(&row, "retention_revision")?;
        let current_retain_until = datetime_from_row(&row, "retain_until", backend)?;
        let current_legal_hold = bool_from_row(&row, "legal_hold", backend)?;
        if !matches!(status.as_str(), "staging" | "ready")
            || current_revision != request.expected_retention_revision
        {
            return Err(ArtifactDataError::SnapshotRetentionPrecondition);
        }
        let retain_until = request
            .extend_retain_until
            .unwrap_or_else(|| current_retain_until.to_owned());
        if retain_until < current_retain_until {
            return Err(ArtifactDataError::SnapshotRetentionPrecondition);
        }
        let legal_hold = request.legal_hold.unwrap_or(current_legal_hold);
        if retain_until == current_retain_until && legal_hold == current_legal_hold {
            return Err(ArtifactDataError::SnapshotRetentionPrecondition);
        }
        let retention_revision = current_revision
            .checked_add(1)
            .ok_or(ArtifactDataError::SnapshotRetentionPrecondition)?;
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_data_snapshots
                     SET retention_revision = {}, retain_until = {}, legal_hold = {}
                     WHERE tenant_id = {} AND snapshot_id = {} AND retention_revision = {}
                       AND status IN ('staging', 'ready')",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                ),
                vec![
                    revision_value(retention_revision)?,
                    backend.datetime_value(retain_until.to_owned()),
                    legal_hold.into(),
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.snapshot_id),
                    revision_value(current_revision)?,
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if updated.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotRetentionPrecondition);
        }
        let completed = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_snapshot_retention_operations
                     (tenant_id, snapshot_id, idempotency_key, request_digest,
                      expected_retention_revision, retention_revision, retain_until,
                      legal_hold, actor_id, trace_id, correlation_id, reason, completed_at)
                     VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                    backend.placeholder(8),
                    backend.placeholder(9),
                    backend.placeholder(10),
                    backend.placeholder(11),
                    backend.placeholder(12),
                    backend.now_sql(),
                ),
                vec![
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.snapshot_id),
                    backend.uuid_value(request.context.idempotency_key),
                    request_digest.into(),
                    revision_value(request.expected_retention_revision)?,
                    revision_value(retention_revision)?,
                    backend.datetime_value(retain_until.to_owned()),
                    legal_hold.into(),
                    backend.uuid_value(request.context.actor_id),
                    request.context.trace_id.clone().into(),
                    backend.uuid_value(request.context.correlation_id),
                    request.reason.into(),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if completed.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotRetentionPrecondition);
        }
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactDataSnapshotRetentionUpdated {
                        snapshot_id: request.snapshot_id,
                        tenant_id: request.tenant_id,
                        retention_revision,
                        retain_until: retain_until.to_owned(),
                        legal_hold,
                    },
                ),
            )
            .await
            .map_err(snapshot_storage_error)?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(ArtifactDataSnapshotRetention {
            snapshot_id: request.snapshot_id,
            retention_revision,
            retain_until,
            legal_hold,
        })
    }
}

#[derive(Clone)]
pub struct SeaOrmArtifactDataSnapshotCollectionService<A> {
    db: DatabaseConnection,
    storage: StorageRuntime,
    authorizer: A,
    infrastructure: ControlPlaneInfrastructure,
}

impl<A> SeaOrmArtifactDataSnapshotCollectionService<A>
where
    A: ArtifactDataSnapshotCollectionAuthorizer,
{
    pub fn new(db: DatabaseConnection, storage: StorageRuntime, authorizer: A) -> Self {
        let infrastructure = ControlPlaneInfrastructure::for_database(db.clone());
        Self::with_infrastructure(db, storage, authorizer, infrastructure)
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        storage: StorageRuntime,
        authorizer: A,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            storage,
            authorizer,
            infrastructure,
        }
    }

    pub async fn collect(
        &self,
        request: ArtifactDataSnapshotCollectionRequest,
        policy: &dyn ArtifactDataSnapshotCollectionPolicy,
    ) -> Result<ArtifactDataSnapshotCollectionResult, ArtifactDataError> {
        validate_collection_request(&request)?;
        self.authorizer.authorize_collection(&request).await?;
        if policy.snapshot_id() != request.policy_snapshot_id {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        let now = self.infrastructure.now();
        let (checkpoint, candidates) = self
            .load_collection_candidates(&request, now.to_owned())
            .await?;
        let page_len = candidates.len();
        let mut examined = 0;
        let mut last = None;
        let mut result = ArtifactDataSnapshotCollectionResult::default();
        let mut first_error = None;
        for (position, candidate) in candidates {
            if result.collected >= u64::from(request.limit) {
                break;
            }
            examined += 1;
            last = Some(position);
            let outcome = match candidate {
                Ok(candidate) => {
                    self.collect_candidate(&request, policy, &candidate, now.to_owned())
                        .await
                }
                Err(error) => Err(error),
            };
            match outcome {
                Ok(Some(resumed)) => {
                    result.collected += 1;
                    if resumed {
                        result.resumed += 1;
                    }
                }
                Ok(None) => result.retained += 1,
                Err(error) => {
                    // A failed claim remains durable and retryable. Continue
                    // independent work, but do not report a successful sweep.
                    tracing::warn!(
                        tenant_id = %request.tenant_id,
                        snapshot_id = %position.id,
                        "Snapshot collection candidate failed; collection remains unresolved"
                    );
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        let next = if examined == page_len && page_len < MAX_SNAPSHOT_COLLECTION_SCAN as usize {
            None
        } else {
            last
        };
        advance_scan_checkpoint(
            &self.db,
            request.tenant_id,
            SnapshotScanKind::Collection,
            &checkpoint,
            next,
        )
        .await
        .map_err(snapshot_storage_error)?;
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(result)
    }

    async fn collect_candidate(
        &self,
        request: &ArtifactDataSnapshotCollectionRequest,
        policy: &dyn ArtifactDataSnapshotCollectionPolicy,
        candidate: &CollectionCandidate,
        now: DateTime<Utc>,
    ) -> Result<Option<bool>, ArtifactDataError> {
        let resumed = candidate.status == "collecting";
        let work = if resumed {
            self.load_collection_work(request.tenant_id, candidate.snapshot.snapshot_id)
                .await?
        } else {
            if candidate.snapshot.legal_hold
                || candidate.snapshot.retain_until > now
                || !policy.may_collect(&candidate.snapshot).await?
            {
                return Ok(None);
            }
            self.start_collection(request, &candidate.snapshot, now)
                .await?
        };
        let objects = self.load_snapshot_storage_keys(&work).await?;
        for storage_key in &objects {
            let path = Path::from(storage_key.as_str());
            match self.storage.objects.delete(&path).await {
                Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
                Err(error) => return Err(snapshot_storage_error(error)),
            }
            crate::collection_absence::confirm_absence(&self.storage, &path)
                .await
                .map_err(snapshot_storage_error)?;
        }
        self.finish_collection(&work, objects.len() as u64).await?;
        Ok(Some(resumed))
    }

    // Live keyset scan: rank preserves recovery/retention priority, UUID
    // makes each rank deterministic. A state change behind the cursor is
    // revisited on wrap; it never becomes deletion authority.
    async fn load_collection_candidates(
        &self,
        request: &ArtifactDataSnapshotCollectionRequest,
        now: DateTime<Utc>,
    ) -> Result<
        (
            ScanCheckpoint,
            Vec<(ScanPosition, Result<CollectionCandidate, ArtifactDataError>)>,
        ),
        ArtifactDataError,
    > {
        let transaction = self.db.begin().await.map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, request.tenant_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let checkpoint = load_scan_checkpoint_on(
            &transaction,
            request.tenant_id,
            SnapshotScanKind::Collection,
        )
        .await
        .map_err(snapshot_storage_error)?;
        let mark = |n| backend.placeholder(n);
        let mut values = vec![
            backend.uuid_value(request.tenant_id),
            backend.bool_value(false),
            backend.datetime_value(now),
        ];
        let after = if let Some(position) = checkpoint.position {
            values.push(position.rank.into());
            values.push(backend.uuid_value(position.id));
            format!(
                "WHERE scan_rank > {0} OR (scan_rank = {0} AND snapshot_id > {1})",
                mark(4),
                mark(5)
            )
        } else {
            String::new()
        };
        values.push(i64::from(MAX_SNAPSHOT_COLLECTION_SCAN).into());
        let limit = mark(values.len());
        let rows = transaction.query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("WITH ranked AS (
                SELECT snapshot.*, namespace.module_slug, namespace.data_contract_revision,
                       namespace.data_contract_digest,
                       CASE WHEN snapshot.status = 'collecting' THEN 0
                            WHEN snapshot.legal_hold = {} AND snapshot.retain_until <= {} THEN 1
                            ELSE 2 END AS scan_rank
                FROM module_artifact_data_snapshots snapshot
                JOIN module_artifact_data_namespaces namespace
                  ON namespace.tenant_id = snapshot.tenant_id AND namespace.data_owner_id = snapshot.data_owner_id
                 AND namespace.namespace_instance_id = snapshot.namespace_instance_id
                WHERE snapshot.tenant_id = {} AND snapshot.status IN ('ready', 'collecting')
                AND NOT EXISTS (SELECT 1 FROM module_artifact_data_snapshot_holds hold
                    WHERE hold.tenant_id = snapshot.tenant_id AND hold.snapshot_id = snapshot.snapshot_id
                      AND hold.released_at IS NULL)
            ) SELECT * FROM ranked {after} ORDER BY scan_rank, snapshot_id LIMIT {limit}",
                mark(2), mark(3), mark(1)),
            values,
        )).await.map_err(snapshot_storage_error)?;
        let mut candidates = Vec::with_capacity(rows.len());
        for row in rows {
            let position = ScanPosition {
                rank: row
                    .try_get("", "scan_rank")
                    .map_err(snapshot_storage_error)?,
                id: uuid_from_row(&row, "snapshot_id", backend)?,
            };
            candidates.push((position, collection_candidate_from_row(row, backend)));
        }
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok((checkpoint, candidates))
    }

    async fn start_collection(
        &self,
        request: &ArtifactDataSnapshotCollectionRequest,
        candidate: &ArtifactDataSnapshotCollectionCandidate,
        now: DateTime<Utc>,
    ) -> Result<CollectionWork, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, request.tenant_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        let row = lock_snapshot(&transaction, request.tenant_id, candidate.snapshot_id).await?;
        ensure_snapshot_has_no_active_holds(&transaction, request.tenant_id, candidate.snapshot_id)
            .await?;
        ensure_snapshot_puts_settled(&transaction, request.tenant_id, candidate.snapshot_id)
            .await?;
        let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
        if status == "collecting" {
            let work =
                collection_work_in(&transaction, request.tenant_id, candidate.snapshot_id).await?;
            transaction.commit().await.map_err(snapshot_storage_error)?;
            return Ok(work);
        }
        let retention_revision = positive_u64(&row, "retention_revision")?;
        let retain_until = datetime_from_row(&row, "retain_until", backend)?;
        let legal_hold = bool_from_row(&row, "legal_hold", backend)?;
        if status != "ready"
            || retention_revision != candidate.retention_revision
            || legal_hold
            || retain_until > now
        {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        let snapshot_objects =
            query_stored_snapshot_objects(&transaction, request.tenant_id, candidate.snapshot_id)
                .await?;
        if u64::try_from(snapshot_objects.len()).ok() != Some(candidate.object_count) {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        for object in &snapshot_objects {
            let storage_key = object
                .snapshot_storage_key
                .as_deref()
                .ok_or(ArtifactDataError::SnapshotIntegrity)?;
            retire_private_object_key(
                &transaction,
                request.tenant_id,
                candidate.scope.data_owner_id,
                candidate.scope.namespace_instance_id,
                storage_key,
            )
            .await?;
        }

        let collection_id = self.infrastructure.new_id();
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_snapshot_collections
                     (collection_id, tenant_id, snapshot_id, data_owner_id,
                      namespace_instance_id, policy_snapshot_id, actor_id, trace_id,
                      correlation_id, idempotency_key, reason, object_count, collecting_at, completed_at)
                     VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, NULL)",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                    backend.placeholder(8),
                    backend.placeholder(9),
                    backend.placeholder(10),
                    backend.placeholder(11),
                    backend.placeholder(12),
                    backend.now_sql(),
                ),
                vec![
                    backend.uuid_value(collection_id),
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(candidate.snapshot_id),
                    backend.uuid_value(candidate.scope.data_owner_id),
                    backend.uuid_value(candidate.scope.namespace_instance_id),
                    request.policy_snapshot_id.clone().into(),
                    backend.uuid_value(request.context.actor_id),
                    request.context.trace_id.clone().into(),
                    backend.uuid_value(request.context.correlation_id),
                    backend.uuid_value(request.context.idempotency_key),
                    request.reason.clone().into(),
                    revision_value(candidate.object_count)?,
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_data_snapshots SET status = 'collecting'
                     WHERE tenant_id = {} AND snapshot_id = {} AND status = 'ready'
                       AND retention_revision = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(candidate.snapshot_id),
                    revision_value(candidate.retention_revision)?,
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if updated.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(CollectionWork {
            collection_id,
            tenant_id: request.tenant_id,
            snapshot_id: candidate.snapshot_id,
            data_owner_id: candidate.scope.data_owner_id,
            namespace_instance_id: candidate.scope.namespace_instance_id,
            module_slug: candidate.scope.module_slug.clone(),
            data_contract_revision: candidate.scope.data_contract_revision,
            policy_snapshot_id: request.policy_snapshot_id.clone(),
            context: request.context.clone(),
            object_count: candidate.object_count,
        })
    }

    async fn load_collection_work(
        &self,
        tenant_id: Uuid,
        snapshot_id: Uuid,
    ) -> Result<CollectionWork, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        let row = lock_snapshot(&transaction, tenant_id, snapshot_id).await?;
        let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
        if status != "collecting" {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        ensure_snapshot_has_no_active_holds(&transaction, tenant_id, snapshot_id).await?;
        ensure_snapshot_puts_settled(&transaction, tenant_id, snapshot_id).await?;
        let work = collection_work_in(&transaction, tenant_id, snapshot_id).await?;
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(work)
    }

    async fn load_snapshot_storage_keys(
        &self,
        work: &CollectionWork,
    ) -> Result<Vec<String>, ArtifactDataError> {
        let transaction = self.db.begin().await.map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, work.tenant_id).await?;
        let objects =
            query_stored_snapshot_objects(&transaction, work.tenant_id, work.snapshot_id).await?;
        if objects.len() > MAX_SNAPSHOT_OBJECTS
            || u64::try_from(objects.len()).ok() != Some(work.object_count)
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let mut keys = Vec::with_capacity(objects.len());
        for object in objects {
            let storage_key = object
                .snapshot_storage_key
                .ok_or(ArtifactDataError::SnapshotIntegrity)?;
            let allocation = private_object_key_state(
                &transaction,
                work.tenant_id,
                work.data_owner_id,
                work.namespace_instance_id,
                &storage_key,
            )
            .await?;
            if !matches!(allocation, Some((ref state, true)) if state == "published") {
                return Err(ArtifactDataError::SnapshotIntegrity);
            }
            keys.push(storage_key);
        }
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(keys)
    }

    async fn finish_collection(
        &self,
        work: &CollectionWork,
        deleted_objects: u64,
    ) -> Result<(), ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(snapshot_storage_error)?;
        configure_tenant_scope(&transaction, work.tenant_id).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(snapshot_storage_error)?;
        if deleted_objects != work.object_count {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        let row = lock_snapshot(&transaction, work.tenant_id, work.snapshot_id).await?;
        ensure_snapshot_has_no_active_holds(&transaction, work.tenant_id, work.snapshot_id).await?;
        let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
        if status != "collecting" {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        let collection = collection_work_in(&transaction, work.tenant_id, work.snapshot_id).await?;
        if collection != *work {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        let completed = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_data_snapshot_collections
                     SET completed_at = {}, create_idempotency_key = {}, create_request_digest = {}
                     WHERE tenant_id = {} AND snapshot_id = {} AND collection_id = {}
                       AND completed_at IS NULL
                       AND create_idempotency_key IS NULL AND create_request_digest IS NULL",
                    backend.now_sql(),
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                ),
                vec![
                    backend.uuid_value(uuid_from_row(&row, "idempotency_key", backend)?),
                    row.try_get::<String>("", "request_digest")
                        .map_err(snapshot_storage_error)?
                        .into(),
                    backend.uuid_value(work.tenant_id),
                    backend.uuid_value(work.snapshot_id),
                    backend.uuid_value(work.collection_id),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if completed.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &work.context,
                    DomainEvent::ModuleArtifactDataSnapshotCollected {
                        collection_id: work.collection_id,
                        snapshot_id: work.snapshot_id,
                        tenant_id: work.tenant_id,
                        module_slug: work.module_slug.clone(),
                        data_contract_revision: work.data_contract_revision,
                        policy_snapshot_id: work.policy_snapshot_id.clone(),
                        deleted_objects,
                    },
                ),
            )
            .await
            .map_err(snapshot_storage_error)?;
        let deleted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "DELETE FROM module_artifact_data_snapshots
                     WHERE tenant_id = {} AND snapshot_id = {} AND status = 'collecting'",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(work.tenant_id),
                    backend.uuid_value(work.snapshot_id),
                ],
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if deleted.rows_affected() != 1 {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        transaction.commit().await.map_err(snapshot_storage_error)?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct CollectionCandidate {
    snapshot: ArtifactDataSnapshotCollectionCandidate,
    status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CollectionWork {
    collection_id: Uuid,
    tenant_id: Uuid,
    snapshot_id: Uuid,
    data_owner_id: Uuid,
    namespace_instance_id: Uuid,
    module_slug: String,
    data_contract_revision: u64,
    policy_snapshot_id: String,
    context: ModuleCommandContext,
    object_count: u64,
}

#[derive(Clone, Debug, Serialize)]
struct LogicalSnapshotManifest {
    scope: ArtifactDataScope,
    source_namespace_revision: u64,
    records: Vec<ArtifactDataRecord>,
    objects: Vec<ArtifactDataObject>,
    indexes: Vec<SnapshotIndex>,
    index_contract_digest: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct StoredSnapshotManifest {
    scope: ArtifactDataScope,
    source_namespace_revision: u64,
    records: Vec<ArtifactDataRecord>,
    objects: Vec<SnapshotObject>,
    indexes: Vec<SnapshotIndex>,
    index_contract_digest: Option<String>,
}

impl StoredSnapshotManifest {
    fn logical(&self) -> LogicalSnapshotManifest {
        LogicalSnapshotManifest {
            scope: self.scope.clone(),
            source_namespace_revision: self.source_namespace_revision,
            records: self.records.clone(),
            objects: self
                .objects
                .iter()
                .map(|item| item.object.clone())
                .collect(),
            indexes: self.indexes.clone(),
            index_contract_digest: self.index_contract_digest.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SnapshotIndex {
    index_name: String,
    index_value: String,
    data_key: String,
}

#[derive(Clone, Debug)]
struct SnapshotObject {
    object: ArtifactDataObject,
    source_storage_key: String,
    snapshot_storage_key: Option<String>,
}

async fn query_snapshot_records<C: ConnectionTrait>(
    connection: &C,
    scope: &ArtifactDataScope,
) -> Result<Vec<ArtifactDataRecord>, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT data_key, value, revision FROM module_artifact_data
                 WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
                 ORDER BY data_key ASC LIMIT {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                MAX_SNAPSHOT_RECORDS + 1,
            ),
            scope_values(scope, backend)?,
        ))
        .await
        .map_err(snapshot_storage_error)?
        .into_iter()
        .map(|row| {
            Ok(ArtifactDataRecord {
                key: row
                    .try_get("", "data_key")
                    .map_err(snapshot_storage_error)?,
                value: row.try_get("", "value").map_err(snapshot_storage_error)?,
                revision: positive_u64(&row, "revision")?,
            })
        })
        .collect()
}

async fn query_source_objects<C: ConnectionTrait>(
    connection: &C,
    scope: &ArtifactDataScope,
) -> Result<Vec<SnapshotObject>, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT object_name, content_type, size_bytes, digest_sha256, revision, storage_key
                 FROM module_artifact_data_objects
                 WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
                 ORDER BY object_name ASC LIMIT {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                MAX_SNAPSHOT_OBJECTS + 1,
            ),
            scope_values(scope, backend)?,
        ))
        .await
        .map_err(snapshot_storage_error)?
        .into_iter()
        .map(snapshot_object_from_source_row)
        .collect()
}

async fn query_snapshot_indexes<C: ConnectionTrait>(
    connection: &C,
    scope: &ArtifactDataScope,
) -> Result<Vec<SnapshotIndex>, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT index_name, index_value, data_key FROM module_artifact_data_indexes
                 WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
                 ORDER BY index_name ASC, index_value ASC, data_key ASC LIMIT {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                MAX_SNAPSHOT_INDEX_ROWS + 1,
            ),
            scope_values(scope, backend)?,
        ))
        .await
        .map_err(snapshot_storage_error)?
        .into_iter()
        .map(|row| {
            Ok(SnapshotIndex {
                index_name: row
                    .try_get("", "index_name")
                    .map_err(snapshot_storage_error)?,
                index_value: row
                    .try_get("", "index_value")
                    .map_err(snapshot_storage_error)?,
                data_key: row
                    .try_get("", "data_key")
                    .map_err(snapshot_storage_error)?,
            })
        })
        .collect()
}

async fn query_index_contract<C: ConnectionTrait>(
    connection: &C,
    scope: &ArtifactDataScope,
) -> Result<Option<String>, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT contract_digest FROM module_artifact_data_index_contracts
                 WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            scope_values(scope, backend)?,
        ))
        .await
        .map_err(snapshot_storage_error)?
        .map(|row| {
            row.try_get("", "contract_digest")
                .map_err(snapshot_storage_error)
        })
        .transpose()
}

async fn persist_snapshot_rows(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    snapshot_id: Uuid,
    records: &[ArtifactDataRecord],
    objects: &[SnapshotObject],
    indexes: &[SnapshotIndex],
    index_contract: Option<&str>,
) -> Result<(), ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    for record in records {
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data_snapshot_records (tenant_id, snapshot_id, data_key, value, revision) VALUES ({}, {}, {}, {}, {})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5)), vec![
            backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id), record.key.clone().into(), record.value.clone().into(), revision_value(record.revision)?])).await.map_err(snapshot_storage_error)?;
    }
    for object in objects {
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data_snapshot_objects (tenant_id, snapshot_id, object_name, content_type, size_bytes, digest_sha256, revision, source_storage_key, snapshot_storage_key) VALUES ({}, {}, {}, {}, {}, {}, {}, {}, NULL)",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7), backend.placeholder(8)), vec![
            backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id), object.object.name.clone().into(), object.object.content_type.clone().into(), revision_value(object.object.size_bytes)?, object.object.digest_sha256.clone().into(), revision_value(object.object.revision)?, object.source_storage_key.clone().into()])).await.map_err(snapshot_storage_error)?;
    }
    for index in indexes {
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data_snapshot_indexes (tenant_id, snapshot_id, index_name, index_value, data_key) VALUES ({}, {}, {}, {}, {})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5)), vec![
            backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id), index.index_name.clone().into(), index.index_value.clone().into(), index.data_key.clone().into()])).await.map_err(snapshot_storage_error)?;
    }
    if let Some(digest) = index_contract {
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data_snapshot_index_contracts (tenant_id, snapshot_id, contract_digest) VALUES ({}, {}, {})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)), vec![backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id), digest.to_owned().into()])).await.map_err(snapshot_storage_error)?;
    }
    Ok(())
}

pub(crate) async fn load_manifest<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    snapshot_id: Uuid,
) -> Result<StoredSnapshotManifest, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    let snapshot_row = lock_snapshot(connection, tenant_id, snapshot_id).await?;
    let scope = snapshot_scope_from_row(&snapshot_row, backend)?;
    let source_namespace_revision = positive_u64(&snapshot_row, "source_namespace_revision")?;
    let records = connection.query_all_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "SELECT data_key, value, revision FROM module_artifact_data_snapshot_records WHERE tenant_id = {} AND snapshot_id = {} ORDER BY data_key ASC LIMIT {}",
        backend.placeholder(1), backend.placeholder(2), MAX_SNAPSHOT_RECORDS + 1), vec![backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id)])).await.map_err(snapshot_storage_error)?.into_iter().map(|row| Ok(ArtifactDataRecord { key: row.try_get("", "data_key").map_err(snapshot_storage_error)?, value: row.try_get("", "value").map_err(snapshot_storage_error)?, revision: positive_u64(&row, "revision")? })).collect::<Result<Vec<_>, ArtifactDataError>>()?;
    let objects = query_stored_snapshot_objects(connection, tenant_id, snapshot_id).await?;
    let indexes = connection.query_all_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "SELECT index_name, index_value, data_key FROM module_artifact_data_snapshot_indexes WHERE tenant_id = {} AND snapshot_id = {} ORDER BY index_name ASC, index_value ASC, data_key ASC LIMIT {}",
        backend.placeholder(1), backend.placeholder(2), MAX_SNAPSHOT_INDEX_ROWS + 1), vec![backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id)])).await.map_err(snapshot_storage_error)?.into_iter().map(|row| Ok(SnapshotIndex { index_name: row.try_get("", "index_name").map_err(snapshot_storage_error)?, index_value: row.try_get("", "index_value").map_err(snapshot_storage_error)?, data_key: row.try_get("", "data_key").map_err(snapshot_storage_error)? })).collect::<Result<Vec<_>, ArtifactDataError>>()?;
    let index_contract_digest = connection.query_one_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "SELECT contract_digest FROM module_artifact_data_snapshot_index_contracts WHERE tenant_id = {} AND snapshot_id = {}",
        backend.placeholder(1), backend.placeholder(2)), vec![backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id)])).await.map_err(snapshot_storage_error)?.map(|row| row.try_get("", "contract_digest").map_err(snapshot_storage_error)).transpose()?;
    Ok(StoredSnapshotManifest {
        scope,
        source_namespace_revision,
        records,
        objects,
        indexes,
        index_contract_digest,
    })
}

async fn query_stored_snapshot_objects<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    snapshot_id: Uuid,
) -> Result<Vec<SnapshotObject>, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    connection.query_all_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "SELECT object_name, content_type, size_bytes, digest_sha256, revision, source_storage_key, snapshot_storage_key FROM module_artifact_data_snapshot_objects WHERE tenant_id = {} AND snapshot_id = {} ORDER BY object_name ASC LIMIT {}",
        backend.placeholder(1), backend.placeholder(2), MAX_SNAPSHOT_OBJECTS + 1), vec![backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id)])).await.map_err(snapshot_storage_error)?.into_iter().map(snapshot_object_from_snapshot_row).collect()
}

pub(crate) async fn lock_snapshot<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    snapshot_id: Uuid,
) -> Result<sea_orm::QueryResult, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    connection.query_one_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "SELECT snapshot.*, namespace.module_slug, namespace.data_contract_revision, namespace.data_contract_digest
         FROM module_artifact_data_snapshots snapshot JOIN module_artifact_data_namespaces namespace
           ON namespace.tenant_id = snapshot.tenant_id AND namespace.data_owner_id = snapshot.data_owner_id
          AND namespace.namespace_instance_id = snapshot.namespace_instance_id
         WHERE snapshot.tenant_id = {} AND snapshot.snapshot_id = {}{}",
        backend.placeholder(1), backend.placeholder(2), namespace_lock_clause(backend)), vec![backend.uuid_value(tenant_id), backend.uuid_value(snapshot_id)])).await.map_err(snapshot_storage_error)?.ok_or(ArtifactDataError::SnapshotPrecondition)
}

fn command_context_from_row(
    row: &sea_orm::QueryResult,
    tenant_id: Uuid,
    backend: SupportedBackend,
) -> Result<ModuleCommandContext, ArtifactDataError> {
    let context = ModuleCommandContext {
        actor_id: uuid_from_row(row, "actor_id", backend)?,
        tenant_id: Some(tenant_id),
        trace_id: row
            .try_get("", "trace_id")
            .map_err(snapshot_storage_error)?,
        correlation_id: uuid_from_row(row, "correlation_id", backend)?,
        idempotency_key: uuid_from_row(row, "idempotency_key", backend)?,
    };
    context
        .validate()
        .map_err(|error| ArtifactDataError::Storage(error.to_string()))?;
    Ok(context)
}

/// Serialize on immutable target identity, then replay the exact operation
/// before testing mutable staging eligibility. A state-filtered lock can miss
/// a row that becomes verified while a competing restore holds its lock.
async fn admit_restore_namespace(
    transaction: &DatabaseTransaction,
    request: &ArtifactDataRestoreRequest,
    request_digest: &str,
) -> Result<Option<ArtifactDataRestoreResult>, ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let locked = lock_restore_target_identity(transaction, request).await?;
    if let Some(result) = find_restore_operation_in(transaction, request, request_digest).await? {
        return Ok(Some(result));
    }
    if !locked {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    let mut values = scope_values(&request.target, backend)?;
    values.push(backend.uuid_value(request.context.idempotency_key));
    let cancelled = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT restore_request_digest FROM module_artifact_data_restore_cancellations
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} AND restore_id={}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4)
            ),
            values,
        ))
        .await
        .map_err(snapshot_storage_error)?;
    if let Some(row) = cancelled {
        if row
            .try_get::<String>("", "restore_request_digest")
            .map_err(snapshot_storage_error)?
            != request_digest
        {
            return Err(ArtifactDataError::IdempotencyConflict);
        }
        return Err(ArtifactDataError::RestorePrecondition);
    }
    let mut values = scope_values(&request.target, backend)?;
    values.push(backend.uuid_value(request.context.idempotency_key));
    let draining = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_artifact_data_snapshot_holds
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
            AND holder_kind='restore' AND holder_id={} AND drain_cancel_id IS NOT NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4)
            ),
            values,
        ))
        .await
        .map_err(snapshot_storage_error)?;
    if draining.is_some() {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    ensure_recovery_restore_identity_on(transaction, request, request_digest).await?;
    // This separate read sees mutable eligibility after acquiring the lock.
    // Keep the namespace's existing ownership, contract and reference fence.
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT namespace_revision FROM module_artifact_data_namespaces
         WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
           AND state = 'staging' AND data_contract_digest = {} AND purged_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM module_artifact_data_owner_references reference
                           WHERE reference.tenant_id = {} AND reference.data_owner_id = {}
                             AND reference.namespace_instance_id = {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3)
            ),
            {
                let mut values = scope_values(&request.target, backend)?;
                values.push(request.target.data_contract_digest.clone().into());
                values
            },
        ))
        .await
        .map_err(snapshot_storage_error)?
        .ok_or(ArtifactDataError::RestorePrecondition)?;
    if positive_u64(&row, "namespace_revision")? != request.expected_namespace_revision {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(None)
}

/// A recovery-owned namespace is not a general-purpose restore destination.
/// Bind the inner restore to the immutable outer prepare command, including
/// its actor and full owner scope, before any hold or copy can be reserved.
async fn ensure_recovery_restore_identity_on(
    transaction: &DatabaseTransaction,
    request: &ArtifactDataRestoreRequest,
    request_digest: &str,
) -> Result<(), ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let rows = transaction.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT installation_id, source_snapshot_id, source_namespace_instance_id,
                    idempotency_key, request_digest, prepare_request_json, authorization_json, status
             FROM module_artifact_data_namespace_recovery_operations
             WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
             LIMIT 2",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
        ),
        scope_values(&request.target, backend)?,
    )).await.map_err(snapshot_storage_error)?;
    let row = match rows.as_slice() {
        [] => return Ok(()),
        [row] => row,
        _ => return Err(ArtifactDataError::RestorePrecondition),
    };
    let prepare: crate::data_post_purge_recovery::PrepareRecoveryRequest = serde_json::from_str(
        &row.try_get::<String>("", "prepare_request_json")
            .map_err(snapshot_storage_error)?,
    )
    .map_err(snapshot_storage_error)?;
    let original: crate::ArtifactDataPurgeAuthorizationContext = serde_json::from_str(
        &row.try_get::<String>("", "authorization_json")
            .map_err(snapshot_storage_error)?,
    )
    .map_err(snapshot_storage_error)?;
    let status: String = row.try_get("", "status").map_err(snapshot_storage_error)?;
    let prepare_digest: String = row
        .try_get("", "request_digest")
        .map_err(snapshot_storage_error)?;
    if status != "staging"
        || prepare.context.tenant_id != Some(request.target.tenant_id)
        || prepare.context.idempotency_key != request.context.idempotency_key
        || uuid_from_row(row, "idempotency_key", backend)? != prepare.context.idempotency_key
        || uuid_from_row(row, "source_snapshot_id", backend)? != prepare.source_snapshot_id
        || uuid_from_row(row, "installation_id", backend)? != prepare.installation_id
        || original.installation_id != prepare.installation_id
        || original.data_owner_id != request.target.data_owner_id
        || uuid_from_row(row, "source_namespace_instance_id", backend)?
            != original.scope.namespace_instance_id
        || original.scope.namespace_instance_id == request.target.namespace_instance_id
        || crate::idempotency::semantic_request_digest(&prepare).map_err(snapshot_storage_error)?
            != prepare_digest
    {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    let expected = ArtifactDataRestoreRequest {
        snapshot_id: prepare.source_snapshot_id,
        target: ArtifactDataScope {
            namespace_instance_id: request.target.namespace_instance_id,
            ..original.scope
        },
        expected_namespace_revision: 1,
        context: prepare.context,
        reason: prepare.reason,
    };
    if crate::idempotency::semantic_request_digest(&expected).map_err(snapshot_storage_error)?
        != request_digest
    {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

async fn lock_restore_target_identity(
    transaction: &DatabaseTransaction,
    request: &ArtifactDataRestoreRequest,
) -> Result<bool, ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let locked = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT namespace_instance_id FROM module_artifact_data_namespaces
                 WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}{}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                namespace_lock_clause(backend),
            ),
            scope_values(&request.target, backend)?,
        ))
        .await
        .map_err(snapshot_storage_error)?;
    Ok(locked.is_some())
}

async fn ensure_namespace_empty(
    transaction: &DatabaseTransaction,
    scope: &ArtifactDataScope,
) -> Result<(), ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    for table in [
        "module_artifact_data",
        "module_artifact_data_objects",
        "module_artifact_data_indexes",
        "module_artifact_data_index_contracts",
    ] {
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 FROM {table} WHERE tenant_id = {} AND data_owner_id = {} \
                     AND namespace_instance_id = {} LIMIT 1",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                scope_values(scope, backend)?,
            ))
            .await
            .map_err(snapshot_storage_error)?;
        if row.is_some() {
            return Err(ArtifactDataError::RestorePrecondition);
        }
    }
    Ok(())
}

async fn persist_restore_rows(
    transaction: &DatabaseTransaction,
    scope: &ArtifactDataScope,
    manifest: &StoredSnapshotManifest,
    objects: &[SnapshotObject],
    copied: &[String],
) -> Result<(), ArtifactDataError> {
    if objects.len() != copied.len() || manifest.objects.len() != objects.len() {
        return Err(ArtifactDataError::SnapshotIntegrity);
    }
    if !manifest
        .objects
        .iter()
        .zip(objects)
        .all(|(manifest_object, copied_object)| manifest_object.object == copied_object.object)
    {
        return Err(ArtifactDataError::SnapshotIntegrity);
    }
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    for record in &manifest.records {
        let value_size_bytes = artifact_data_value_size(&record.value)?;
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data (tenant_id, data_owner_id, namespace_instance_id, data_key, value, value_size_bytes, revision, updated_at) VALUES ({}, {}, {}, {}, {}, {}, {}, {})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7), backend.now_sql()), vec![backend.uuid_value(scope.tenant_id), backend.uuid_value(scope.data_owner_id), backend.uuid_value(scope.namespace_instance_id), record.key.clone().into(), record.value.clone().into(), revision_value(value_size_bytes)?, revision_value(record.revision)?])).await.map_err(snapshot_storage_error)?;
    }
    for (object, storage_key) in objects.iter().zip(copied) {
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data_objects (tenant_id, data_owner_id, namespace_instance_id, object_name, storage_key, content_type, size_bytes, digest_sha256, revision, created_at, updated_at) VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7), backend.placeholder(8), backend.placeholder(9), backend.now_sql(), backend.now_sql()), vec![backend.uuid_value(scope.tenant_id), backend.uuid_value(scope.data_owner_id), backend.uuid_value(scope.namespace_instance_id), object.object.name.clone().into(), storage_key.clone().into(), object.object.content_type.clone().into(), revision_value(object.object.size_bytes)?, object.object.digest_sha256.clone().into(), revision_value(object.object.revision)?])).await.map_err(snapshot_storage_error)?;
    }
    for index in &manifest.indexes {
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data_indexes (tenant_id, data_owner_id, namespace_instance_id, index_name, index_value, data_key) VALUES ({}, {}, {}, {}, {}, {})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6)), vec![backend.uuid_value(scope.tenant_id), backend.uuid_value(scope.data_owner_id), backend.uuid_value(scope.namespace_instance_id), index.index_name.clone().into(), index.index_value.clone().into(), index.data_key.clone().into()])).await.map_err(snapshot_storage_error)?;
    }
    if let Some(digest) = &manifest.index_contract_digest {
        transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "INSERT INTO module_artifact_data_index_contracts (tenant_id, data_owner_id, namespace_instance_id, contract_digest, bound_at) VALUES ({}, {}, {}, {}, {})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.now_sql()), vec![backend.uuid_value(scope.tenant_id), backend.uuid_value(scope.data_owner_id), backend.uuid_value(scope.namespace_instance_id), digest.clone().into()])).await.map_err(snapshot_storage_error)?;
    }
    Ok(())
}

async fn find_restore_operation_in<C: ConnectionTrait>(
    connection: &C,
    request: &ArtifactDataRestoreRequest,
    request_digest: &str,
) -> Result<Option<ArtifactDataRestoreResult>, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    let row = connection.query_one_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "SELECT request_digest, snapshot_id, namespace_revision, restored_records, restored_objects FROM module_artifact_data_restore_operations WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {} AND idempotency_key = {}",
        backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4)), vec![backend.uuid_value(request.target.tenant_id), backend.uuid_value(request.target.data_owner_id), backend.uuid_value(request.target.namespace_instance_id), backend.uuid_value(request.context.idempotency_key)])).await.map_err(snapshot_storage_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let stored_digest: String = row
        .try_get("", "request_digest")
        .map_err(snapshot_storage_error)?;
    let snapshot_id = uuid_from_row(&row, "snapshot_id", backend)?;
    if stored_digest != request_digest || snapshot_id != request.snapshot_id {
        return Err(ArtifactDataError::IdempotencyConflict);
    }
    Ok(Some(ArtifactDataRestoreResult {
        snapshot_id,
        namespace_revision: positive_u64(&row, "namespace_revision")?,
        restored_records: nonnegative_u64(&row, "restored_records")?,
        restored_objects: nonnegative_u64(&row, "restored_objects")?,
    }))
}

async fn find_retention_operation<C: ConnectionTrait>(
    connection: &C,
    request: &ArtifactDataSnapshotRetentionUpdateRequest,
    request_digest: &str,
) -> Result<Option<ArtifactDataSnapshotRetention>, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, retention_revision, retain_until, legal_hold
                 FROM module_artifact_data_snapshot_retention_operations
                 WHERE tenant_id = {} AND snapshot_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(request.tenant_id),
                backend.uuid_value(request.snapshot_id),
                backend.uuid_value(request.context.idempotency_key),
            ],
        ))
        .await
        .map_err(snapshot_storage_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let stored_digest: String = row
        .try_get("", "request_digest")
        .map_err(snapshot_storage_error)?;
    if stored_digest != request_digest {
        return Err(ArtifactDataError::IdempotencyConflict);
    }
    Ok(Some(ArtifactDataSnapshotRetention {
        snapshot_id: request.snapshot_id,
        retention_revision: positive_u64(&row, "retention_revision")?,
        retain_until: datetime_from_row(&row, "retain_until", backend)?,
        legal_hold: bool_from_row(&row, "legal_hold", backend)?,
    }))
}

fn collection_candidate_from_row(
    row: sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<CollectionCandidate, ArtifactDataError> {
    let snapshot_id = uuid_from_row(&row, "snapshot_id", backend)?;
    let scope = ArtifactDataScope {
        tenant_id: uuid_from_row(&row, "tenant_id", backend)?,
        data_owner_id: uuid_from_row(&row, "data_owner_id", backend)?,
        namespace_instance_id: uuid_from_row(&row, "namespace_instance_id", backend)?,
        data_contract_digest: row
            .try_get("", "data_contract_digest")
            .map_err(snapshot_storage_error)?,
        module_slug: row
            .try_get("", "module_slug")
            .map_err(snapshot_storage_error)?,
        data_contract_revision: positive_u64(&row, "data_contract_revision")?,
        policy_revision: positive_u64(&row, "policy_revision")?,
    };
    scope.validate()?;
    Ok(CollectionCandidate {
        snapshot: ArtifactDataSnapshotCollectionCandidate {
            snapshot_id,
            scope,
            retention_revision: positive_u64(&row, "retention_revision")?,
            retain_until: datetime_from_row(&row, "retain_until", backend)?,
            legal_hold: bool_from_row(&row, "legal_hold", backend)?,
            object_count: nonnegative_u64(&row, "object_count")?,
        },
        status: row.try_get("", "status").map_err(snapshot_storage_error)?,
    })
}

async fn reserve_restore_snapshot_hold_on<C: ConnectionTrait>(
    db: &C,
    request: &ArtifactDataRestoreRequest,
    request_digest: &str,
) -> Result<(), ArtifactDataError> {
    let backend =
        SupportedBackend::new(db.get_database_backend()).map_err(snapshot_storage_error)?;
    // The caller holds the immutable target namespace lock. Permit exact
    // retries, but refuse a second active operation on the same destination.
    // Also prevent a released operation ID from being reused for another
    // source snapshot (the historical hold primary key includes snapshot_id).
    let mut values = scope_values(&request.target, backend)?;
    values.extend([
        backend.uuid_value(request.context.idempotency_key),
        backend.uuid_value(request.snapshot_id),
        request_digest.to_owned().into(),
    ]);
    let conflicting = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_artifact_data_snapshot_holds
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
              AND holder_kind='restore' AND (
                  (holder_id={} AND (snapshot_id<>{} OR request_digest<>{}))
                  OR (released_at IS NULL AND holder_id<>{})
              ) LIMIT 1",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(4)
            ),
            values,
        ))
        .await
        .map_err(snapshot_storage_error)?;
    if conflicting.is_some() {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    db.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO module_artifact_data_snapshot_holds
         (tenant_id, snapshot_id, holder_kind, holder_id, data_owner_id, namespace_instance_id,
          request_digest, created_at, released_at)
         VALUES ({}, {}, 'restore', {}, {}, {}, {}, {}, NULL)
         ON CONFLICT (tenant_id, snapshot_id, holder_kind, holder_id) DO NOTHING",
            backend.placeholder(1),
            backend.placeholder(2),
            backend.placeholder(3),
            backend.placeholder(4),
            backend.placeholder(5),
            backend.placeholder(6),
            backend.now_sql(),
        ),
        vec![
            backend.uuid_value(request.target.tenant_id),
            backend.uuid_value(request.snapshot_id),
            backend.uuid_value(request.context.idempotency_key),
            backend.uuid_value(request.target.data_owner_id),
            backend.uuid_value(request.target.namespace_instance_id),
            request_digest.to_owned().into(),
        ],
    ))
    .await
    .map_err(snapshot_storage_error)?;
    let row = db.query_one_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "SELECT 1 FROM module_artifact_data_snapshot_holds
         WHERE tenant_id = {} AND snapshot_id = {} AND holder_kind = 'restore' AND holder_id = {}
          AND data_owner_id = {} AND namespace_instance_id = {} AND request_digest = {} AND released_at IS NULL",
        backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),
        backend.placeholder(4),backend.placeholder(5),backend.placeholder(6),
    ), vec![backend.uuid_value(request.target.tenant_id),backend.uuid_value(request.snapshot_id),
            backend.uuid_value(request.context.idempotency_key),backend.uuid_value(request.target.data_owner_id),
            backend.uuid_value(request.target.namespace_instance_id),request_digest.to_owned().into()]))
        .await.map_err(snapshot_storage_error)?;
    if row.is_none() {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

async fn release_restore_snapshot_hold_on<C: ConnectionTrait>(
    db: &C,
    request: &ArtifactDataRestoreRequest,
    request_digest: &str,
) -> Result<(), ArtifactDataError> {
    let backend =
        SupportedBackend::new(db.get_database_backend()).map_err(snapshot_storage_error)?;
    let released = db.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "UPDATE module_artifact_data_snapshot_holds SET released_at = {}
         WHERE tenant_id = {} AND snapshot_id = {} AND holder_kind = 'restore' AND holder_id = {}
          AND data_owner_id = {} AND namespace_instance_id = {} AND request_digest = {} AND released_at IS NULL",
        backend.now_sql(),backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),
        backend.placeholder(4),backend.placeholder(5),backend.placeholder(6),
    ), vec![backend.uuid_value(request.target.tenant_id),backend.uuid_value(request.snapshot_id),
            backend.uuid_value(request.context.idempotency_key),backend.uuid_value(request.target.data_owner_id),
            backend.uuid_value(request.target.namespace_instance_id),request_digest.to_owned().into()]))
        .await.map_err(snapshot_storage_error)?;
    if released.rows_affected() != 1 {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

// Called with the source snapshot lock held. Admission takes that same lock.
async fn ensure_snapshot_puts_settled<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    snapshot_id: Uuid,
) -> Result<(), ArtifactDataError> {
    let backend =
        SupportedBackend::new(db.get_database_backend()).map_err(snapshot_storage_error)?;
    let unresolved = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_artifact_data_snapshot_put_effects effect
            JOIN module_artifact_data_snapshot_copy_intents intent
              ON intent.tenant_id=effect.tenant_id AND intent.intent_id=effect.intent_id
            WHERE effect.tenant_id={} AND intent.snapshot_id={}
              AND intent.operation_kind='snapshot' AND effect.returned_at IS NULL
              AND effect.reconciled_at IS NULL LIMIT 1",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                backend.uuid_value(tenant_id),
                backend.uuid_value(snapshot_id),
            ],
        ))
        .await
        .map_err(snapshot_storage_error)?;
    if unresolved.is_some() {
        return Err(ArtifactDataError::SnapshotPrecondition);
    }
    Ok(())
}

async fn ensure_snapshot_has_no_active_holds<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    snapshot_id: Uuid,
) -> Result<(), ArtifactDataError> {
    let backend =
        SupportedBackend::new(db.get_database_backend()).map_err(snapshot_storage_error)?;
    let held = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_artifact_data_snapshot_holds
         WHERE tenant_id = {} AND snapshot_id = {} AND released_at IS NULL LIMIT 1",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![
                backend.uuid_value(tenant_id),
                backend.uuid_value(snapshot_id),
            ],
        ))
        .await
        .map_err(snapshot_storage_error)?;
    if held.is_some() {
        return Err(ArtifactDataError::SnapshotCollectionPrecondition);
    }
    Ok(())
}

async fn collection_work_in<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    snapshot_id: Uuid,
) -> Result<CollectionWork, ArtifactDataError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(snapshot_storage_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT collection.*, namespace.module_slug, namespace.data_contract_revision
                 FROM module_artifact_data_snapshot_collections collection
                 JOIN module_artifact_data_namespaces namespace
                   ON namespace.tenant_id = collection.tenant_id AND namespace.data_owner_id = collection.data_owner_id
                  AND namespace.namespace_instance_id = collection.namespace_instance_id
                 WHERE collection.tenant_id = {} AND collection.snapshot_id = {} AND collection.completed_at IS NULL",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![
                backend.uuid_value(tenant_id),
                backend.uuid_value(snapshot_id),
            ],
        ))
        .await
        .map_err(snapshot_storage_error)?
        .ok_or(ArtifactDataError::SnapshotCollectionPrecondition)?;
    let stored_tenant_id = uuid_from_row(&row, "tenant_id", backend)?;
    let context = command_context_from_row(&row, stored_tenant_id, backend)?;
    if stored_tenant_id != tenant_id {
        return Err(ArtifactDataError::SnapshotCollectionPrecondition);
    }
    Ok(CollectionWork {
        collection_id: uuid_from_row(&row, "collection_id", backend)?,
        tenant_id: stored_tenant_id,
        snapshot_id: uuid_from_row(&row, "snapshot_id", backend)?,
        data_owner_id: uuid_from_row(&row, "data_owner_id", backend)?,
        namespace_instance_id: uuid_from_row(&row, "namespace_instance_id", backend)?,
        module_slug: row
            .try_get("", "module_slug")
            .map_err(snapshot_storage_error)?,
        data_contract_revision: positive_u64(&row, "data_contract_revision")?,
        policy_snapshot_id: row
            .try_get("", "policy_snapshot_id")
            .map_err(snapshot_storage_error)?,
        context,
        object_count: nonnegative_u64(&row, "object_count")?,
    })
}

fn snapshot_scope_from_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<ArtifactDataScope, ArtifactDataError> {
    Ok(ArtifactDataScope {
        tenant_id: uuid_from_row(row, "tenant_id", backend)?,
        data_owner_id: uuid_from_row(row, "data_owner_id", backend)?,
        namespace_instance_id: uuid_from_row(row, "namespace_instance_id", backend)?,
        data_contract_digest: row
            .try_get("", "data_contract_digest")
            .map_err(snapshot_storage_error)?,
        module_slug: row
            .try_get("", "module_slug")
            .map_err(snapshot_storage_error)?,
        data_contract_revision: positive_u64(row, "data_contract_revision")?,
        policy_revision: positive_u64(row, "policy_revision")?,
    })
}

pub(crate) fn snapshot_from_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<ArtifactDataSnapshot, ArtifactDataError> {
    let digest: Option<String> = row
        .try_get("", "manifest_digest")
        .map_err(snapshot_storage_error)?;
    snapshot_from_row_with_digest(
        row,
        backend,
        digest.ok_or(ArtifactDataError::SnapshotPrecondition)?,
    )
}

fn snapshot_from_row_with_digest(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    manifest_digest: String,
) -> Result<ArtifactDataSnapshot, ArtifactDataError> {
    Ok(ArtifactDataSnapshot {
        snapshot_id: uuid_from_row(row, "snapshot_id", backend)?,
        scope: snapshot_scope_from_row(row, backend)?,
        source_namespace_revision: positive_u64(row, "source_namespace_revision")?,
        retention_revision: positive_u64(row, "retention_revision")?,
        manifest_digest,
        structured_record_count: nonnegative_u64(row, "structured_record_count")?,
        object_count: nonnegative_u64(row, "object_count")?,
        total_object_bytes: nonnegative_u64(row, "total_object_bytes")?,
        retain_until: datetime_from_row(row, "retain_until", backend)?,
        legal_hold: bool_from_row(row, "legal_hold", backend)?,
    })
}

fn snapshot_object_from_source_row(
    row: sea_orm::QueryResult,
) -> Result<SnapshotObject, ArtifactDataError> {
    let object = object_from_row(&row)?;
    Ok(SnapshotObject {
        object,
        source_storage_key: row
            .try_get("", "storage_key")
            .map_err(snapshot_storage_error)?,
        snapshot_storage_key: None,
    })
}

fn snapshot_object_from_snapshot_row(
    row: sea_orm::QueryResult,
) -> Result<SnapshotObject, ArtifactDataError> {
    let object = object_from_row(&row)?;
    Ok(SnapshotObject {
        object,
        source_storage_key: row
            .try_get("", "source_storage_key")
            .map_err(snapshot_storage_error)?,
        snapshot_storage_key: row
            .try_get("", "snapshot_storage_key")
            .map_err(snapshot_storage_error)?,
    })
}

fn object_from_row(row: &sea_orm::QueryResult) -> Result<ArtifactDataObject, ArtifactDataError> {
    let object = ArtifactDataObject {
        name: row
            .try_get("", "object_name")
            .map_err(snapshot_storage_error)?,
        content_type: row
            .try_get("", "content_type")
            .map_err(snapshot_storage_error)?,
        size_bytes: positive_u64(row, "size_bytes")?,
        digest_sha256: row
            .try_get("", "digest_sha256")
            .map_err(snapshot_storage_error)?,
        revision: positive_u64(row, "revision")?,
    };
    object.validate()?;
    Ok(object)
}

fn validate_create_request(
    request: &ArtifactDataSnapshotCreateRequest,
) -> Result<(), ArtifactDataError> {
    request.scope.validate()?;
    if request.expected_namespace_revision == 0
        || !valid_command_context(request.scope.tenant_id, &request.context)
        || !valid_reason(&request.reason)
    {
        return Err(ArtifactDataError::SnapshotPrecondition);
    }
    Ok(())
}

fn validate_restore_request(request: &ArtifactDataRestoreRequest) -> Result<(), ArtifactDataError> {
    request.target.validate()?;
    if request.snapshot_id.is_nil()
        || request.expected_namespace_revision == 0
        || !valid_command_context(request.target.tenant_id, &request.context)
        || !valid_reason(&request.reason)
    {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

fn validate_retention_update_request(
    request: &ArtifactDataSnapshotRetentionUpdateRequest,
) -> Result<(), ArtifactDataError> {
    if request.tenant_id.is_nil()
        || request.snapshot_id.is_nil()
        || request.expected_retention_revision == 0
        || !valid_command_context(request.tenant_id, &request.context)
        || !valid_reason(&request.reason)
        || (request.extend_retain_until.is_none() && request.legal_hold.is_none())
    {
        return Err(ArtifactDataError::SnapshotRetentionPrecondition);
    }
    Ok(())
}

fn validate_collection_request(
    request: &ArtifactDataSnapshotCollectionRequest,
) -> Result<(), ArtifactDataError> {
    if request.tenant_id.is_nil()
        || !valid_command_context(request.tenant_id, &request.context)
        || !valid_reason(&request.reason)
        || !valid_policy_snapshot_id(&request.policy_snapshot_id)
        || request.limit == 0
        || request.limit > MAX_SNAPSHOT_COLLECTION_BATCH
    {
        return Err(ArtifactDataError::SnapshotCollectionPrecondition);
    }
    Ok(())
}

// Terminal replay depends on the immutable cancellation, authorization and
// absence ledgers, not the source snapshot or mutable target contents.
async fn load_restore_cleanup_finalization_on(
    transaction: &DatabaseTransaction,
    request: &ArtifactDataRestoreCancelRequest,
    evidence: &ArtifactDataRestoreCleanupEvidence,
    completion_digest: &str,
    restore_digest: &str,
    cancel_digest: &str,
) -> Result<Option<ArtifactDataRestoreCancellation>, ArtifactDataError> {
    let restore = &request.restore;
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let mark = |n| backend.placeholder(n);
    let mut values = scope_values(&restore.target, backend)?;
    values.extend([
        backend.uuid_value(restore.context.idempotency_key),
        backend.uuid_value(request.context.idempotency_key),
    ]);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT * FROM module_artifact_data_restore_cancellations
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
                AND (restore_id={} OR cancel_id={})",
                mark(1),
                mark(2),
                mark(3),
                mark(4),
                mark(5)
            ),
            values,
        ))
        .await
        .map_err(snapshot_storage_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    if uuid_from_row(&row, "restore_id", backend)? != restore.context.idempotency_key
        || uuid_from_row(&row, "snapshot_id", backend)? != restore.snapshot_id
        || uuid_from_row(&row, "cancel_id", backend)? != request.context.idempotency_key
        || row
            .try_get::<String>("", "restore_request_digest")
            .map_err(snapshot_storage_error)?
            != restore_digest
        || row
            .try_get::<String>("", "cancel_request_digest")
            .map_err(snapshot_storage_error)?
            != cancel_digest
        || row
            .try_get::<Option<String>>("", "cleanup_completion_digest")
            .map_err(snapshot_storage_error)?
            .as_deref()
            != Some(completion_digest)
    {
        return Err(ArtifactDataError::IdempotencyConflict);
    }
    let mut values = scope_values(&restore.target, backend)?;
    values.push(backend.uuid_value(restore.context.idempotency_key));
    let authorization = transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT a.evidence_id,a.evidence_digest,a.inventory_digest
            FROM module_artifact_data_restore_cleanup_authorizations a
            JOIN module_artifact_data_restore_cleanup_absences x
              ON x.tenant_id=a.tenant_id AND x.data_owner_id=a.data_owner_id
              AND x.namespace_instance_id=a.namespace_instance_id AND x.restore_id=a.restore_id
              AND x.cancel_id=a.cancel_id AND x.evidence_id=a.evidence_id
              AND x.inventory_digest=a.inventory_digest AND x.object_count=a.reserved_objects
            JOIN module_artifact_data_snapshot_holds h
              ON h.tenant_id=a.tenant_id AND h.data_owner_id=a.data_owner_id
              AND h.namespace_instance_id=a.namespace_instance_id AND h.holder_kind='restore'
              AND h.holder_id=a.restore_id AND h.snapshot_id=a.snapshot_id
              AND h.request_digest=a.restore_request_digest
              AND h.released_at IS NOT NULL AND h.drain_cancel_id IS NULL
            WHERE a.tenant_id={} AND a.data_owner_id={} AND a.namespace_instance_id={} AND a.restore_id={}",
            mark(1),mark(2),mark(3),mark(4)),
        values,
    )).await.map_err(snapshot_storage_error)?.ok_or(ArtifactDataError::SnapshotIntegrity)?;
    if uuid_from_row(&authorization, "evidence_id", backend)? != evidence.evidence_id
        || authorization
            .try_get::<String>("", "evidence_digest")
            .map_err(snapshot_storage_error)?
            != evidence.evidence_digest
        || authorization
            .try_get::<String>("", "inventory_digest")
            .map_err(snapshot_storage_error)?
            != evidence.inventory_digest
    {
        return Err(ArtifactDataError::IdempotencyConflict);
    }
    Ok(Some(ArtifactDataRestoreCancellation {
        snapshot_id: restore.snapshot_id,
        restore_id: restore.context.idempotency_key,
        cancelled_at: datetime_from_row(&row, "cancelled_at", backend)?,
    }))
}

/// Load the original absence observation for exactly this authorization.
fn validate_restore_version_attempt(
    scope: &ArtifactDataScope,
    attempt: &ArtifactDataRestoreVersionAttempt,
) -> Result<(), ArtifactDataError> {
    let bucket = attempt.bucket.as_bytes();
    let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let region = attempt.region.split('-').collect::<Vec<_>>();
    let commercial_region = matches!(region.as_slice(), [area, name, number]
        if ["us","eu","ap","sa","ca","me","af","il","mx"].contains(area)
        && !name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase())
        && !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()));
    if attempt.attempt_id.is_nil()
        || attempt.executor_id.is_nil()
        || attempt.bucket_owner.len() != 12
        || !attempt.bucket_owner.bytes().all(|c| c.is_ascii_digit())
        || !(3..=63).contains(&bucket.len())
        || !alnum(bucket[0])
        || !alnum(bucket[bucket.len() - 1])
        || !bucket.iter().all(|&c| alnum(c) || c == b'-')
        || ["xn--", "sthree-", "amzn-s3-demo-"]
            .iter()
            .any(|p| attempt.bucket.starts_with(*p))
        || ["-s3alias", "--ol-s3", "--x-s3", "--table-s3"]
            .iter()
            .any(|p| attempt.bucket.ends_with(*p))
        || !commercial_region
        || attempt.region.len() > 64
        || !canonical_restore_cleanup_key(scope, &attempt.storage_key)
        || attempt.version_id == "null"
        || !(1..=2048).contains(&attempt.version_id.len())
        || !attempt.version_id.bytes().all(|c| (33..=126).contains(&c))
        || [
            &attempt.plan_digest,
            &attempt.fence_digest,
            &attempt.deployment_digest,
        ]
        .iter()
        .any(|digest| !crate::installation::valid_digest(digest))
    {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

async fn load_restore_version_attempt_on(
    transaction: &DatabaseTransaction,
    restore: &ArtifactDataRestoreRequest,
    attempt_id: Uuid,
) -> Result<sea_orm::QueryResult, ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let mark = |n| backend.placeholder(n);
    let mut values = scope_values(&restore.target, backend)?;
    values.extend([
        backend.uuid_value(restore.context.idempotency_key),
        backend.uuid_value(attempt_id),
    ]);
    transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT *,settled_at IS NOT NULL AS settled FROM module_artifact_data_restore_version_attempts
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
              AND restore_id={} AND attempt_id={}",mark(1),mark(2),mark(3),mark(4),mark(5)),
        values,
    )).await.map_err(snapshot_storage_error)?.ok_or(ArtifactDataError::RestorePrecondition)
}

fn restore_version_attempt_from_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<ArtifactDataRestoreVersionAttempt, ArtifactDataError> {
    let field = |name| {
        row.try_get::<String>("", name)
            .map_err(snapshot_storage_error)
    };
    Ok(ArtifactDataRestoreVersionAttempt {
        attempt_id: uuid_from_row(row, "attempt_id", backend)?,
        executor_id: uuid_from_row(row, "executor_id", backend)?,
        bucket_owner: field("bucket_owner")?,
        bucket: field("bucket")?,
        region: field("region")?,
        storage_key: field("storage_key")?,
        version_id: field("version_id")?,
        delete_marker: row
            .try_get("", "delete_marker")
            .map_err(snapshot_storage_error)?,
        plan_digest: field("plan_digest")?,
        fence_digest: field("fence_digest")?,
        deployment_digest: field("deployment_digest")?,
    })
}

fn verify_version_settlement_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    settlement: &ArtifactDataRestoreVersionSettlement,
) -> Result<DateTime<Utc>, ArtifactDataError> {
    if uuid_from_row(row, "settlement_evidence_id", backend)? != settlement.evidence_id
        || uuid_from_row(row, "settlement_attestor_id", backend)? != settlement.attestor_id
        || row
            .try_get::<String>("", "settlement_evidence_digest")
            .map_err(snapshot_storage_error)?
            != settlement.evidence_digest
    {
        return Err(ArtifactDataError::IdempotencyConflict);
    }
    datetime_from_row(row, "settled_at", backend)
}

async fn ensure_restore_versions_settled(
    transaction: &DatabaseTransaction,
    restore: &ArtifactDataRestoreRequest,
) -> Result<(), ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let mark = |n| backend.placeholder(n);
    let mut values = scope_values(&restore.target, backend)?;
    values.push(backend.uuid_value(restore.context.idempotency_key));
    if transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_artifact_data_restore_version_attempts
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
              AND restore_id={} AND settled_at IS NULL LIMIT 1",
                mark(1),
                mark(2),
                mark(3),
                mark(4)
            ),
            values,
        ))
        .await
        .map_err(snapshot_storage_error)?
        .is_some()
    {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

async fn ensure_restore_deletes_settled(
    transaction: &DatabaseTransaction,
    restore: &ArtifactDataRestoreRequest,
) -> Result<(), ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let mark = |n| backend.placeholder(n);
    let mut values = scope_values(&restore.target, backend)?;
    values.push(backend.uuid_value(restore.context.idempotency_key));
    if transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_artifact_data_restore_delete_effects
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={}
              AND restore_id={} AND returned_at IS NULL AND reconciled_at IS NULL LIMIT 1",
                mark(1),
                mark(2),
                mark(3),
                mark(4)
            ),
            values,
        ))
        .await
        .map_err(snapshot_storage_error)?
        .is_some()
    {
        return Err(ArtifactDataError::RestorePrecondition);
    }
    Ok(())
}

async fn load_restore_cleanup_absence_on(
    transaction: &DatabaseTransaction,
    restore: &ArtifactDataRestoreRequest,
    authorization: &ArtifactDataRestoreCleanupAuthorization,
) -> Result<Option<DateTime<Utc>>, ArtifactDataError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(snapshot_storage_error)?;
    let mark = |n| backend.placeholder(n);
    let mut values = scope_values(&restore.target, backend)?;
    values.push(backend.uuid_value(restore.context.idempotency_key));
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT * FROM module_artifact_data_restore_cleanup_absences
            WHERE tenant_id={} AND data_owner_id={} AND namespace_instance_id={} AND restore_id={}",
                mark(1),
                mark(2),
                mark(3),
                mark(4)
            ),
            values,
        ))
        .await
        .map_err(snapshot_storage_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    if uuid_from_row(&row, "cancel_id", backend)? != authorization.preflight.drain.cancel_id
        || uuid_from_row(&row, "evidence_id", backend)? != authorization.evidence.evidence_id
        || row
            .try_get::<String>("", "inventory_digest")
            .map_err(snapshot_storage_error)?
            != authorization.preflight.inventory_digest
        || nonnegative_u64(&row, "object_count")? != authorization.preflight.reserved_objects
    {
        return Err(ArtifactDataError::SnapshotIntegrity);
    }
    Ok(Some(datetime_from_row(&row, "observed_at", backend)?))
}

/// Only an exact canonical restore allocation in this private namespace can
/// be authorized. The ledger's owner columns do not validate path syntax.
fn canonical_restore_cleanup_key(scope: &ArtifactDataScope, key: &str) -> bool {
    let prefix = format!(
        "module-artifact-data/objects/tenants/{}/owners/{}/instances/{}/",
        scope.tenant_id, scope.data_owner_id, scope.namespace_instance_id
    );
    let Some(suffix) = key.strip_prefix(&prefix) else {
        return false;
    };
    let parts = suffix.split('/').collect::<Vec<_>>();
    let [year, month, day, _, file] = parts.as_slice() else {
        return false;
    };
    let Ok(date) = chrono::NaiveDate::parse_from_str(&format!("{year}-{month}-{day}"), "%Y-%m-%d")
    else {
        return false;
    };
    let Some(created_at) = date.and_hms_opt(0, 0, 0) else {
        return false;
    };
    let Some(id) = file.strip_suffix(".restore") else {
        return false;
    };
    let Ok(id) = Uuid::parse_str(id) else {
        return false;
    };
    ObjectKey::chronological(
        "module-artifact-data",
        ObjectZone::Objects,
        ObjectScope::Namespace {
            tenant_id: scope.tenant_id,
            owner_id: scope.data_owner_id,
            instance_id: scope.namespace_instance_id,
        },
        created_at.and_utc(),
        id,
        "restore",
    )
    .is_ok_and(|canonical| canonical.to_string() == key)
}

fn valid_command_context(tenant_id: Uuid, context: &ModuleCommandContext) -> bool {
    context.tenant_id == Some(tenant_id) && context.validate().is_ok()
}

fn valid_policy_snapshot_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_POLICY_SNAPSHOT_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

fn valid_reason(reason: &str) -> bool {
    !reason.trim().is_empty()
        && reason.trim() == reason
        && reason.len() <= MAX_SNAPSHOT_REASON_BYTES
}

fn same_data_namespace(left: &ArtifactDataScope, right: &ArtifactDataScope) -> bool {
    left.tenant_id == right.tenant_id
        && left.data_owner_id == right.data_owner_id
        && left.namespace_instance_id == right.namespace_instance_id
        && left.data_contract_digest == right.data_contract_digest
}

fn manifest_matches_snapshot(
    manifest: &StoredSnapshotManifest,
    snapshot: &ArtifactDataSnapshot,
) -> bool {
    let total_object_bytes = manifest.objects.iter().try_fold(0_u64, |total, object| {
        total.checked_add(object.object.size_bytes)
    });
    same_data_namespace(&manifest.scope, &snapshot.scope)
        && manifest.scope.policy_revision == snapshot.scope.policy_revision
        && manifest.source_namespace_revision == snapshot.source_namespace_revision
        && u64::try_from(manifest.records.len()).ok() == Some(snapshot.structured_record_count)
        && u64::try_from(manifest.objects.len()).ok() == Some(snapshot.object_count)
        && total_object_bytes == Some(snapshot.total_object_bytes)
}

fn manifest_within_limits(manifest: &StoredSnapshotManifest) -> bool {
    manifest.records.len() <= MAX_SNAPSHOT_RECORDS
        && manifest.objects.len() <= MAX_SNAPSHOT_OBJECTS
        && manifest.indexes.len() <= MAX_SNAPSHOT_INDEX_ROWS
        && manifest
            .objects
            .iter()
            .try_fold(0_u64, |total, object| {
                total.checked_add(object.object.size_bytes)
            })
            .is_some_and(|total| total <= MAX_SNAPSHOT_OBJECT_BYTES)
}

fn enforce_restore_quota(
    manifest: &StoredSnapshotManifest,
    quota: ArtifactDataQuota,
) -> Result<(), ArtifactDataError> {
    let quota = quota.validate()?;
    let structured_records = u64::try_from(manifest.records.len())
        .map_err(|_| ArtifactDataError::SnapshotLimitExceeded)?;
    let structured_bytes = manifest.records.iter().try_fold(0_u64, |total, record| {
        total
            .checked_add(artifact_data_value_size(&record.value)?)
            .ok_or(ArtifactDataError::SnapshotLimitExceeded)
    })?;
    let objects = u64::try_from(manifest.objects.len())
        .map_err(|_| ArtifactDataError::SnapshotLimitExceeded)?;
    let object_bytes = manifest.objects.iter().try_fold(0_u64, |total, object| {
        total
            .checked_add(object.object.size_bytes)
            .ok_or(ArtifactDataError::SnapshotLimitExceeded)
    })?;
    for (resource, limit, attempted) in [
        (
            "structured_records",
            quota.max_structured_records,
            structured_records,
        ),
        (
            "structured_bytes",
            quota.max_structured_bytes,
            structured_bytes,
        ),
        ("objects", quota.max_objects, objects),
        ("object_bytes", quota.max_object_bytes, object_bytes),
    ] {
        if attempted > limit {
            return Err(ArtifactDataError::QuotaExceeded {
                resource,
                limit,
                attempted,
            });
        }
    }
    Ok(())
}

fn digest_json(value: &impl Serialize) -> Result<String, ArtifactDataError> {
    let canonical = canonical_manifest_snapshot_json(value).map_err(snapshot_storage_error)?;
    Ok(format!("sha256:{}", hash_manifest_snapshot(&canonical)))
}

/// Read exactly the immutable owner-declared object, rejecting oversized
/// metadata and bodies before allocating or appending beyond the owner cap.
pub(crate) async fn read_verified_snapshot_object(
    storage: &StorageRuntime,
    key: &str,
    expected_size: u64,
    expected_digest: &str,
) -> Result<bytes::Bytes, ArtifactDataError> {
    if expected_size == 0
        || expected_size > MAX_ARTIFACT_OBJECT_BYTES
        || !crate::installation::valid_digest(expected_digest)
    {
        return Err(ArtifactDataError::SnapshotIntegrity);
    }
    let size =
        usize::try_from(expected_size).map_err(|_| ArtifactDataError::SnapshotLimitExceeded)?;
    let result = storage
        .objects
        .get(&Path::from(key))
        .await
        .map_err(snapshot_storage_error)?;
    if result.meta.size != expected_size {
        return Err(ArtifactDataError::SnapshotIntegrity);
    }
    let mut stream = result.into_stream();
    let mut bytes = Vec::with_capacity(size);
    while let Some(chunk) = stream.try_next().await.map_err(snapshot_storage_error)? {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|end| end > size)
        {
            return Err(ArtifactDataError::SnapshotIntegrity);
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != size || crate::installation::sha256_digest(&bytes) != expected_digest {
        return Err(ArtifactDataError::SnapshotIntegrity);
    }
    Ok(bytes.into())
}

fn scope_values(
    scope: &ArtifactDataScope,
    backend: SupportedBackend,
) -> Result<Vec<SqlValue>, ArtifactDataError> {
    Ok(vec![
        backend.uuid_value(scope.tenant_id),
        backend.uuid_value(scope.data_owner_id),
        backend.uuid_value(scope.namespace_instance_id),
    ])
}

pub(crate) fn positive_u64(
    row: &sea_orm::QueryResult,
    column: &str,
) -> Result<u64, ArtifactDataError> {
    let value: i64 = row.try_get("", column).map_err(snapshot_storage_error)?;
    u64::try_from(value)
        .ok()
        .filter(|value| *value > 0)
        .ok_or(ArtifactDataError::SnapshotIntegrity)
}

fn nonnegative_u64(row: &sea_orm::QueryResult, column: &str) -> Result<u64, ArtifactDataError> {
    let value: i64 = row.try_get("", column).map_err(snapshot_storage_error)?;
    u64::try_from(value).map_err(|_| ArtifactDataError::SnapshotIntegrity)
}

fn bool_from_row(
    row: &sea_orm::QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<bool, ArtifactDataError> {
    match backend {
        SupportedBackend::Postgres => row.try_get("", column).map_err(snapshot_storage_error),
        SupportedBackend::Sqlite => Ok(row
            .try_get::<i64>("", column)
            .map_err(snapshot_storage_error)?
            != 0),
    }
}

pub(crate) fn datetime_from_row(
    row: &sea_orm::QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<DateTime<Utc>, ArtifactDataError> {
    match backend {
        SupportedBackend::Postgres => row.try_get("", column).map_err(snapshot_storage_error),
        SupportedBackend::Sqlite => row
            .try_get::<String>("", column)
            .map_err(snapshot_storage_error)
            .and_then(|value| {
                crate::backend::parse_sqlite_datetime(&value).map_err(snapshot_storage_error)
            }),
    }
}

fn snapshot_storage_error(error: impl std::fmt::Display) -> ArtifactDataError {
    ArtifactDataError::Storage(error.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn command_context(tenant_id: Uuid) -> ModuleCommandContext {
        ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: Some(tenant_id),
            trace_id: "test:artifact-data-snapshot".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        }
    }

    struct CollectionScanAuthorizer;

    #[async_trait::async_trait]
    impl ArtifactDataSnapshotCollectionAuthorizer for CollectionScanAuthorizer {
        async fn authorize_collection(
            &self,
            _request: &ArtifactDataSnapshotCollectionRequest,
        ) -> Result<(), ArtifactDataError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn collection_scan_prioritizes_eligible_snapshots_over_retained_backlog() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite");
        for sql in [
            "CREATE TABLE module_artifact_data_namespaces (
                tenant_id TEXT, data_owner_id TEXT, namespace_instance_id TEXT,
                module_slug TEXT, data_contract_revision INTEGER, data_contract_digest TEXT
            )",
            "CREATE TABLE module_artifact_data_snapshots (
                snapshot_id TEXT PRIMARY KEY, tenant_id TEXT, data_owner_id TEXT,
                namespace_instance_id TEXT, policy_revision INTEGER, status TEXT,
                retention_revision INTEGER, retain_until TEXT, legal_hold INTEGER,
                object_count INTEGER, created_at TEXT
            )",
            "CREATE TABLE module_artifact_data_snapshot_holds (
                tenant_id TEXT, snapshot_id TEXT, released_at TEXT
            )",
            "CREATE TABLE module_artifact_data_snapshot_scan_cursors (
                tenant_id TEXT, scan_kind TEXT, revision BIGINT,
                after_rank INTEGER, after_id TEXT, PRIMARY KEY (tenant_id, scan_kind)
            )",
        ] {
            db.execute_raw(Statement::from_string(sea_orm::DbBackend::Sqlite, sql))
                .await
                .expect("fixture schema");
        }
        let tenant_id = Uuid::new_v4();
        let owner_id = Uuid::new_v4();
        let namespace_id = Uuid::new_v4();
        let backend = SupportedBackend::Sqlite;
        let now = Utc::now();
        let old = now - chrono::Duration::days(2);
        let future = now + chrono::Duration::days(2);
        let scope = || {
            vec![
                backend.uuid_value(tenant_id),
                backend.uuid_value(owner_id),
                backend.uuid_value(namespace_id),
            ]
        };
        let mut namespace_values = scope();
        namespace_values.push(format!("sha256:{}", "0".repeat(64)).into());
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "INSERT INTO module_artifact_data_namespaces VALUES (?1,?2,?3,'snapshot_module',1,?4)",
            namespace_values,
        ))
        .await
        .expect("namespace");

        // More old retained rows than the bounded scan can inspect. Half are
        // legally held and half have an unexpired retention deadline.
        let mut backlog_values = scope();
        backlog_values.extend([
            backend.datetime_value(old),
            backend.datetime_value(future),
            i64::from(MAX_SNAPSHOT_COLLECTION_SCAN).into(),
        ]);
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "WITH RECURSIVE backlog(n) AS (
                SELECT 1 UNION ALL SELECT n+1 FROM backlog WHERE n < ?6
            )
            INSERT INTO module_artifact_data_snapshots
            SELECT printf('00000000-0000-4000-8000-%012x',n),?1,?2,?3,1,'ready',1,
                   CASE WHEN n % 2 = 0 THEN ?4 ELSE ?5 END,
                   CASE WHEN n % 2 = 0 THEN 1 ELSE 0 END,0,?4 FROM backlog",
            backlog_values,
        ))
        .await
        .expect("retained backlog");

        let eligible = Uuid::new_v4();
        let collecting = Uuid::new_v4();
        let held = Uuid::new_v4();
        for (id, status) in [
            (eligible, "ready"),
            (collecting, "collecting"),
            (held, "ready"),
        ] {
            let mut values = scope();
            values.extend([
                backend.uuid_value(id),
                status.into(),
                backend.datetime_value(now),
            ]);
            db.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                "INSERT INTO module_artifact_data_snapshots
                 VALUES (?4,?1,?2,?3,1,?5,1,?6,0,0,?6)",
                values,
            ))
            .await
            .expect("new candidate");
        }
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "INSERT INTO module_artifact_data_snapshot_holds VALUES (?1,?2,NULL)",
            vec![backend.uuid_value(tenant_id), backend.uuid_value(held)],
        ))
        .await
        .expect("active hold");

        let service = SeaOrmArtifactDataSnapshotCollectionService::new(
            db,
            StorageRuntime::in_memory(),
            CollectionScanAuthorizer,
        );
        let request = ArtifactDataSnapshotCollectionRequest {
            tenant_id,
            context: command_context(tenant_id),
            reason: "collection scan regression".into(),
            policy_snapshot_id: "test-policy".into(),
            limit: 1,
        };
        let (checkpoint, candidates) = service
            .load_collection_candidates(&request, now)
            .await
            .expect("bounded candidates");
        assert_eq!(candidates.len(), MAX_SNAPSHOT_COLLECTION_SCAN as usize);
        assert_eq!(candidates[0].0.id, collecting);
        assert_eq!(candidates[1].0.id, eligible);
        assert!(!candidates.iter().any(|(position, _)| position.id == held));
        let last = candidates.last().expect("full page").0;
        advance_scan_checkpoint(
            &service.db,
            tenant_id,
            SnapshotScanKind::Collection,
            &checkpoint,
            Some(last),
        )
        .await
        .expect("advance");
        // A stale scanner must not overwrite the checkpoint.
        advance_scan_checkpoint(
            &service.db,
            tenant_id,
            SnapshotScanKind::Collection,
            &checkpoint,
            None,
        )
        .await
        .expect("stale compare-and-set");
        let (checkpoint, tail) = service
            .load_collection_candidates(&request, now)
            .await
            .expect("tail");
        assert_eq!(tail.len(), 2);
        assert!(
            tail.iter()
                .all(|(position, _)| position.rank == 2 && position.id > last.id)
        );
        advance_scan_checkpoint(
            &service.db,
            tenant_id,
            SnapshotScanKind::Collection,
            &checkpoint,
            None,
        )
        .await
        .expect("wrap");
        let (_, wrapped) = service
            .load_collection_candidates(&request, now)
            .await
            .expect("wrapped");
        assert_eq!(wrapped[0].0.id, collecting);
    }

    #[tokio::test]
    async fn restore_admission_replays_receipt_before_mutable_namespace_state() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite");
        let backend = SupportedBackend::Sqlite;
        for sql in [
            "CREATE TABLE module_artifact_data_namespaces (
                tenant_id TEXT, data_owner_id TEXT, namespace_instance_id TEXT,
                state TEXT, data_contract_digest TEXT, purged_at TEXT, namespace_revision INTEGER
            )",
            "CREATE TABLE module_artifact_data_owner_references (
                tenant_id TEXT, data_owner_id TEXT, namespace_instance_id TEXT
            )",
            "CREATE TABLE module_artifact_data_restore_operations (
                tenant_id TEXT, data_owner_id TEXT, namespace_instance_id TEXT,
                idempotency_key TEXT, request_digest TEXT, snapshot_id TEXT,
                namespace_revision INTEGER, restored_records INTEGER, restored_objects INTEGER
            )",
            "CREATE TABLE module_artifact_data_restore_cancellations (
                tenant_id TEXT, data_owner_id TEXT, namespace_instance_id TEXT,
                restore_id TEXT, restore_request_digest TEXT
            )",
            "CREATE TABLE module_artifact_data_snapshot_holds (
                tenant_id TEXT, data_owner_id TEXT, namespace_instance_id TEXT,
                holder_kind TEXT, holder_id TEXT, drain_cancel_id TEXT
            )",
            "CREATE TABLE module_artifact_data_namespace_recovery_operations (
                tenant_id TEXT, data_owner_id TEXT, namespace_instance_id TEXT,
                installation_id TEXT, source_snapshot_id TEXT, source_namespace_instance_id TEXT,
                idempotency_key TEXT, request_digest TEXT, prepare_request_json TEXT,
                authorization_json TEXT, status TEXT
            )",
        ] {
            db.execute_raw(Statement::from_string(backend.db_backend(), sql))
                .await
                .expect("fixture schema");
        }
        let tenant_id = Uuid::new_v4();
        let target = ArtifactDataScope {
            tenant_id,
            data_owner_id: Uuid::new_v4(),
            namespace_instance_id: Uuid::new_v4(),
            data_contract_digest: format!("sha256:{}", "1".repeat(64)),
            module_slug: "snapshot_module".into(),
            data_contract_revision: 1,
            policy_revision: 1,
        };
        let request = ArtifactDataRestoreRequest {
            snapshot_id: Uuid::new_v4(),
            target,
            expected_namespace_revision: 1,
            context: command_context(tenant_id),
            reason: "restore admission regression".into(),
        };
        let digest = crate::idempotency::semantic_request_digest(&request).expect("digest");
        let mut values = scope_values(&request.target, backend).expect("scope");
        values.push(request.target.data_contract_digest.clone().into());
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "INSERT INTO module_artifact_data_namespaces VALUES (?1,?2,?3,'staging',?4,NULL,1)",
            values,
        ))
        .await
        .expect("target");
        let transaction = db.begin().await.expect("transaction");
        assert_eq!(
            admit_restore_namespace(&transaction, &request, &digest).await,
            Ok(None)
        );
        transaction.commit().await.expect("admission");

        // Recovery reservations own their target before any restore hold exists.
        let prepare = crate::data_post_purge_recovery::PrepareRecoveryRequest {
            installation_id: Uuid::new_v4(),
            expected_reference_revision: 1,
            expected_tombstone_revision: 2,
            source_snapshot_id: request.snapshot_id,
            context: request.context.clone(),
            reason: request.reason.clone(),
        };
        let original = crate::ArtifactDataPurgeAuthorizationContext {
            installation_id: prepare.installation_id,
            data_owner_id: request.target.data_owner_id,
            installation_revision: 1,
            scope: ArtifactDataScope {
                namespace_instance_id: Uuid::new_v4(),
                ..request.target.clone()
            },
        };
        let mut values = scope_values(&request.target, backend).expect("scope");
        values.extend([
            backend.uuid_value(prepare.installation_id),
            backend.uuid_value(prepare.source_snapshot_id),
            backend.uuid_value(original.scope.namespace_instance_id),
            backend.uuid_value(prepare.context.idempotency_key),
            crate::idempotency::semantic_request_digest(&prepare)
                .expect("prepare digest")
                .into(),
            serde_json::to_string(&prepare)
                .expect("prepare JSON")
                .into(),
            serde_json::to_string(&original)
                .expect("authorization JSON")
                .into(),
        ]);
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "INSERT INTO module_artifact_data_namespace_recovery_operations
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'staging')",
            values,
        ))
        .await
        .expect("recovery reservation");
        let transaction = db.begin().await.expect("transaction");
        assert_eq!(
            admit_restore_namespace(&transaction, &request, &digest).await,
            Ok(None)
        );
        let mut wrong_key = request.clone();
        wrong_key.context.idempotency_key = Uuid::new_v4();
        let mut wrong_actor = request.clone();
        wrong_actor.context.actor_id = Uuid::new_v4();
        let mut wrong_snapshot = request.clone();
        wrong_snapshot.snapshot_id = Uuid::new_v4();
        let mut wrong_scope = request.clone();
        wrong_scope.target.policy_revision += 1;
        for wrong in [wrong_key, wrong_actor, wrong_snapshot, wrong_scope] {
            let wrong_digest = crate::idempotency::semantic_request_digest(&wrong).expect("digest");
            assert_eq!(
                admit_restore_namespace(&transaction, &wrong, &wrong_digest).await,
                Err(ArtifactDataError::RestorePrecondition)
            );
        }
        transaction.commit().await.expect("recovery admission");

        // Model a different transaction completing the exact operation while
        // a retry was waiting on the immutable target identity.
        db.execute_raw(Statement::from_string(
            backend.db_backend(),
            "UPDATE module_artifact_data_namespaces SET state='verified',namespace_revision=2",
        ))
        .await
        .expect("terminal target");
        let mut values = scope_values(&request.target, backend).expect("scope");
        values.extend([
            backend.uuid_value(request.context.idempotency_key),
            digest.clone().into(),
            backend.uuid_value(request.snapshot_id),
        ]);
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "INSERT INTO module_artifact_data_restore_operations VALUES (?1,?2,?3,?4,?5,?6,2,3,4)",
            values,
        ))
        .await
        .expect("operation receipt");
        let transaction = db.begin().await.expect("transaction");
        assert_eq!(
            admit_restore_namespace(&transaction, &request, &digest).await,
            Ok(Some(ArtifactDataRestoreResult {
                snapshot_id: request.snapshot_id,
                namespace_revision: 2,
                restored_records: 3,
                restored_objects: 4,
            }))
        );
        assert_eq!(
            admit_restore_namespace(&transaction, &request, "different-digest").await,
            Err(ArtifactDataError::IdempotencyConflict)
        );
        let mut unrelated = request.clone();
        unrelated.context.idempotency_key = Uuid::new_v4();
        assert_eq!(
            admit_restore_namespace(&transaction, &unrelated, &digest).await,
            Err(ArtifactDataError::RestorePrecondition)
        );
        transaction.commit().await.expect("replay");
    }

    #[tokio::test]
    async fn snapshot_object_read_enforces_owner_size_and_digest() {
        let storage = StorageRuntime::in_memory();
        let key = "test/snapshot";
        let bytes = bytes::Bytes::from_static(b"good");
        let digest = crate::installation::sha256_digest(&bytes);
        storage
            .objects
            .put(&Path::from(key), bytes.clone().into())
            .await
            .expect("fixture object");
        assert_eq!(
            read_verified_snapshot_object(&storage, key, 4, &digest)
                .await
                .expect("verified"),
            bytes
        );
        for size in [0, 3, 5, MAX_ARTIFACT_OBJECT_BYTES + 1] {
            assert_eq!(
                read_verified_snapshot_object(&storage, key, size, &digest).await,
                Err(ArtifactDataError::SnapshotIntegrity)
            );
        }
        let wrong_digest = crate::installation::sha256_digest(b"evil");
        assert_eq!(
            read_verified_snapshot_object(&storage, key, 4, &wrong_digest).await,
            Err(ArtifactDataError::SnapshotIntegrity)
        );
    }

    #[test]
    fn snapshot_commands_reject_a_foreign_command_context() {
        let tenant_id = Uuid::new_v4();
        let foreign_context = command_context(Uuid::new_v4());
        let scope = ArtifactDataScope {
            tenant_id,
            data_owner_id: Uuid::new_v4(),
            namespace_instance_id: Uuid::new_v4(),
            data_contract_digest:
                "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                    .to_string(),
            module_slug: "snapshot_module".to_string(),
            data_contract_revision: 1,
            policy_revision: 1,
        };

        assert_eq!(
            validate_create_request(&ArtifactDataSnapshotCreateRequest {
                scope: scope.clone(),
                expected_namespace_revision: 1,
                context: foreign_context.clone(),
                reason: "reject foreign snapshot context".to_string(),
                retain_until: Utc::now(),
                legal_hold: false,
            }),
            Err(ArtifactDataError::SnapshotPrecondition)
        );
        assert_eq!(
            validate_restore_request(&ArtifactDataRestoreRequest {
                snapshot_id: Uuid::new_v4(),
                target: scope,
                expected_namespace_revision: 1,
                context: foreign_context,
                reason: "reject foreign restore context".to_string(),
            }),
            Err(ArtifactDataError::RestorePrecondition)
        );
    }

    fn manifest(
        records: Vec<ArtifactDataRecord>,
        objects: Vec<SnapshotObject>,
    ) -> StoredSnapshotManifest {
        StoredSnapshotManifest {
            scope: ArtifactDataScope {
                tenant_id: Uuid::new_v4(),
                data_owner_id: Uuid::new_v4(),
                namespace_instance_id: Uuid::new_v4(),
                data_contract_digest:
                    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                        .to_string(),
                module_slug: "quota_module".to_string(),
                data_contract_revision: 1,
                policy_revision: 1,
            },
            source_namespace_revision: 1,
            records,
            objects,
            indexes: Vec::new(),
            index_contract_digest: None,
        }
    }

    #[test]
    fn restore_rejects_a_snapshot_outside_the_authorized_quota() {
        let quota = ArtifactDataQuota {
            max_structured_records: 1,
            max_structured_bytes: 5,
            max_objects: 1,
            max_object_bytes: 4,
            ..ArtifactDataQuota::default()
        };
        let record = |key: &str, value| ArtifactDataRecord {
            key: key.to_string(),
            value,
            revision: 1,
        };
        let record_count_error = enforce_restore_quota(
            &manifest(
                vec![record("state/one", json!(1)), record("state/two", json!(2))],
                Vec::new(),
            ),
            quota,
        )
        .expect_err("record count quota");
        assert!(matches!(
            record_count_error,
            ArtifactDataError::QuotaExceeded {
                resource: "structured_records",
                limit: 1,
                attempted: 2,
            }
        ));

        let record_bytes_error = enforce_restore_quota(
            &manifest(vec![record("state/one", json!("1234"))], Vec::new()),
            quota,
        )
        .expect_err("record byte quota");
        assert!(matches!(
            record_bytes_error,
            ArtifactDataError::QuotaExceeded {
                resource: "structured_bytes",
                limit: 5,
                attempted: 6,
            }
        ));

        let object_bytes_error = enforce_restore_quota(
            &manifest(
                Vec::new(),
                vec![SnapshotObject {
                    object: ArtifactDataObject {
                        name: "objects/one.bin".to_string(),
                        content_type: "application/octet-stream".to_string(),
                        size_bytes: 5,
                        digest_sha256: format!("sha256:{}", "0".repeat(64)),
                        revision: 1,
                    },
                    source_storage_key: "private/source".to_string(),
                    snapshot_storage_key: Some("private/snapshot".to_string()),
                }],
            ),
            quota,
        )
        .expect_err("object byte quota");
        assert!(matches!(
            object_bytes_error,
            ArtifactDataError::QuotaExceeded {
                resource: "object_bytes",
                limit: 4,
                attempted: 5,
            }
        ));
    }
}
