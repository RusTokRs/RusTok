//! Durable snapshot and restore copy reservations.
//!
//! Bytes are published only after a reservation. Exact replay retains the
//! owner-selected key; reconciliation requires actual metadata and byte evidence.
//! Missing parents are unresolved, never age-authorized orphan collection.

use chrono::Utc;
use rustok_storage::StorageRuntime;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;
use uuid::Uuid;

use crate::backend::SupportedBackend;
use crate::data_snapshot_scan::{
    ScanPosition, SnapshotScanKind, advance_scan_checkpoint, load_scan_checkpoint_on,
};
use crate::{
    ArtifactDataObject, ArtifactDataScope,
    data::{
        configure_tenant_scope, private_object_key_state, publish_private_object_key_idempotent,
        reserve_private_object_key_on, revision_value, uuid_from_row,
    },
    promotion::digest_json,
};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SnapshotIntentError {
    #[error("Snapshot copy storage error: {0}")]
    Storage(String),
    #[error("Snapshot PUT reconciliation authorization denied")]
    AuthorizationDenied,
    #[error("Snapshot copy command is invalid")]
    InvalidCommand,
    #[error("Copy intent {0} has an invalid state")]
    InvalidIntentState(Uuid),
    #[error("Snapshot copy identity was reused with different evidence")]
    IdempotencyConflict,
    #[error("Snapshot copy source metadata does not match its physical identity")]
    SourceMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotCopyKind {
    Snapshot,
    Restore,
}

impl SnapshotCopyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Restore => "restore",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct SnapshotCopyRequest<'a> {
    /// Namespace that owns the destination physical key.
    pub scope: &'a ArtifactDataScope,
    /// Namespace that currently owns the immutable source bytes. Its identity
    /// is persisted separately so existing operation digests remain stable.
    #[serde(skip_serializing)]
    pub source_scope: &'a ArtifactDataScope,
    pub snapshot_id: Uuid,
    pub operation_id: Uuid,
    pub operation_kind: SnapshotCopyKind,
    pub operation_request_digest: &'a str,
    pub object: &'a ArtifactDataObject,
    pub source_storage_key: &'a str,
}

pub(crate) struct SnapshotCopyIntent {
    pub intent_id: Uuid,
    pub tenant_id: Uuid,
    pub data_owner_id: Uuid,
    pub namespace_instance_id: Uuid,
    pub source_namespace_instance_id: Uuid,
    pub snapshot_id: Uuid,
    pub operation_id: Uuid,
    pub operation_kind: SnapshotCopyKind,
    pub status: String,
    pub operation_request_digest: String,
    pub object_name: String,
    pub target_storage_key: String,
    pub digest_sha256: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciledSnapshotIntentsReceipt {
    pub total_scanned: u64,
    pub committed_resumed: u64,
    pub retained_unresolved: u64,
}

/// Owner-derived immutable identity for external quiescence verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotPutEffectIdentity {
    pub effect_id: Uuid,
    pub tenant_id: Uuid,
    pub intent_id: Uuid,
    pub data_owner_id: Uuid,
    pub namespace_instance_id: Uuid,
    pub source_namespace_instance_id: Uuid,
    pub snapshot_id: Uuid,
    pub operation_id: Uuid,
    pub operation_kind: SnapshotCopyKind,
    pub operation_request_digest: String,
    pub target_storage_key: String,
    pub source_storage_key: String,
    pub digest_sha256: String,
    pub size_bytes: u64,
    pub started_at: chrono::DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotPutDisposition {
    NeverDispatched,
    TerminalNoFurtherEffects,
}

impl SnapshotPutDisposition {
    fn as_str(self) -> &'static str {
        match self {
            Self::NeverDispatched => "never_dispatched",
            Self::TerminalNoFurtherEffects => "terminal_no_further_effects",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotPutReconciliation {
    pub tenant_id: Uuid,
    pub effect_id: Uuid,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
    pub disposition: SnapshotPutDisposition,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotPutReconciliationReceipt {
    pub attestation: SnapshotPutReconciliation,
    pub recorded_at: chrono::DateTime<Utc>,
}

/// Host-only port: independently authenticate the retained evidence and prove
/// that the exact dispatch cannot start or cause further effects, including
/// suspended workers and pending provider requests. Role or HEAD alone is
/// insufficient. No permissive default is provided.
#[async_trait::async_trait]
pub trait SnapshotPutReconciliationAuthorizer: Send + Sync {
    async fn authorize_reconciliation_on(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        request: &SnapshotPutReconciliation,
        identity: &SnapshotPutEffectIdentity,
    ) -> Result<(), SnapshotIntentError>;
}

pub struct ArtifactDataSnapshotIntentService {
    db: DatabaseConnection,
    storage: StorageRuntime,
}

impl ArtifactDataSnapshotIntentService {
    pub fn new(db: DatabaseConnection, storage: StorageRuntime) -> Self {
        Self { db, storage }
    }

    pub(crate) async fn reserve_intent(
        &self,
        request: SnapshotCopyRequest<'_>,
        candidate_target_key: &str,
    ) -> Result<SnapshotCopyIntent, SnapshotIntentError> {
        request.scope.validate().map_err(storage_error)?;
        request.source_scope.validate().map_err(storage_error)?;
        let same_namespace =
            request.scope.namespace_instance_id == request.source_scope.namespace_instance_id;
        if request.snapshot_id.is_nil()
            || request.operation_id.is_nil()
            || request.source_storage_key.is_empty()
            || candidate_target_key.is_empty()
            || request.source_storage_key == candidate_target_key
            || !crate::installation::valid_digest(request.operation_request_digest)
            || !crate::installation::valid_digest(&request.object.digest_sha256)
            || request.object.name.is_empty()
            || request.scope.tenant_id != request.source_scope.tenant_id
            || request.scope.data_owner_id != request.source_scope.data_owner_id
            || request.scope.data_contract_digest != request.source_scope.data_contract_digest
            || (request.operation_kind == SnapshotCopyKind::Snapshot) != same_namespace
        {
            return Err(SnapshotIntentError::InvalidCommand);
        }
        let request_digest = digest_json(&request).map_err(storage_error)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, request.scope.tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let intent_id = Uuid::new_v4();
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_snapshot_copy_intents
                     (intent_id, tenant_id, data_owner_id, namespace_instance_id,
                      source_namespace_instance_id, snapshot_id, operation_id, operation_kind,
                      operation_request_digest, request_digest, object_name, source_storage_key,
                      target_storage_key, digest_sha256, size_bytes, status, created_at)
                     VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'intent', {})
                     ON CONFLICT (tenant_id, data_owner_id, namespace_instance_id, operation_id, operation_kind, object_name)
                     DO NOTHING",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                    backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
                    backend.placeholder(7), backend.placeholder(8), backend.placeholder(9),
                    backend.placeholder(10), backend.placeholder(11), backend.placeholder(12),
                    backend.placeholder(13), backend.placeholder(14), backend.placeholder(15),
                    backend.placeholder(16),
                ),
                vec![
                    backend.uuid_value(intent_id),
                    backend.uuid_value(request.scope.tenant_id),
                    backend.uuid_value(request.scope.data_owner_id),
                    backend.uuid_value(request.scope.namespace_instance_id),
                    backend.uuid_value(request.source_scope.namespace_instance_id),
                    backend.uuid_value(request.snapshot_id),
                    backend.uuid_value(request.operation_id),
                    request.operation_kind.as_str().into(),
                    request.operation_request_digest.to_owned().into(),
                    request_digest.clone().into(),
                    request.object.name.clone().into(),
                    request.source_storage_key.to_owned().into(),
                    candidate_target_key.to_owned().into(),
                    request.object.digest_sha256.clone().into(),
                    revision_value(request.object.size_bytes).map_err(storage_error)?,
                    Utc::now().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        let row =
            transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
            "SELECT * FROM module_artifact_data_snapshot_copy_intents WHERE tenant_id = {}
             AND data_owner_id = {} AND namespace_instance_id = {} AND operation_id = {}
             AND operation_kind = {} AND object_name = {}",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
            backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
        ),
                    vec![
                        backend.uuid_value(request.scope.tenant_id),
                        backend.uuid_value(request.scope.data_owner_id),
                        backend.uuid_value(request.scope.namespace_instance_id),
                        backend.uuid_value(request.operation_id),
                        request.operation_kind.as_str().into(),
                        request.object.name.clone().into(),
                    ],
                ))
                .await
                .map_err(storage_error)?
                .ok_or(SnapshotIntentError::InvalidIntentState(intent_id))?;
        if row
            .try_get::<String>("", "request_digest")
            .map_err(storage_error)?
            != request_digest
        {
            return Err(SnapshotIntentError::IdempotencyConflict);
        }
        let intent = intent_from_row(&row, backend)?;
        if intent.source_namespace_instance_id != request.source_scope.namespace_instance_id {
            return Err(SnapshotIntentError::IdempotencyConflict);
        }
        if !source_metadata_matches(&transaction, &request).await? {
            return Err(SnapshotIntentError::SourceMismatch);
        }
        if inserted.rows_affected() == 1 {
            reserve_private_object_key_on(
                &transaction,
                intent.tenant_id,
                intent.data_owner_id,
                intent.namespace_instance_id,
                &intent.target_storage_key,
            )
            .await
            .map_err(storage_error)?;
        } else {
            let allocation = private_object_key_state(
                &transaction,
                intent.tenant_id,
                intent.data_owner_id,
                intent.namespace_instance_id,
                &intent.target_storage_key,
            )
            .await
            .map_err(storage_error)?;
            let allocation_is_valid = match allocation {
                Some((state, false)) if state == "published" => true,
                Some((state, false)) if state == "reserved" => intent.status != "committed",
                _ => false,
            };
            if !allocation_is_valid {
                return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
            }
        }
        if intent.status != "committed" {
            let source_allocation = private_object_key_state(
                &transaction,
                request.source_scope.tenant_id,
                request.source_scope.data_owner_id,
                request.source_scope.namespace_instance_id,
                request.source_storage_key,
            )
            .await
            .map_err(storage_error)?;
            if !matches!(source_allocation, Some((ref state, false)) if state == "published") {
                return Err(SnapshotIntentError::Storage(
                    "snapshot copy source has no active published physical identity".into(),
                ));
            }
        }
        transaction.commit().await.map_err(storage_error)?;
        Ok(intent)
    }

    /// Commit a fresh dispatch identity before calling the object store.
    /// An unresolved attempt is never replaced or inferred from visible bytes.
    pub(crate) async fn admit_put(
        &self,
        intent: &SnapshotCopyIntent,
    ) -> Result<Uuid, SnapshotIntentError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, intent.tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let row =
            crate::data_snapshot::lock_snapshot(&transaction, intent.tenant_id, intent.snapshot_id)
                .await
                .map_err(storage_error)?;
        let status: String = row.try_get("", "status").map_err(storage_error)?;
        if status
            != match intent.operation_kind {
                SnapshotCopyKind::Snapshot => "staging",
                SnapshotCopyKind::Restore => "ready",
            }
        {
            return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
        }
        let id = Uuid::new_v4();
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_data_snapshot_put_effects
                (effect_id,tenant_id,intent_id,started_at,returned_at,outcome)
                VALUES ({},{},{},{},NULL,NULL)",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.now_sql()
                ),
                vec![
                    backend.uuid_value(id),
                    backend.uuid_value(intent.tenant_id),
                    backend.uuid_value(intent.intent_id),
                ],
            ))
            .await
            .map_err(storage_error)?;
        if inserted.rows_affected() != 1 {
            return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
        }
        transaction.commit().await.map_err(storage_error)?;
        Ok(id)
    }

    /// Settle only an observed terminal provider response; cancellation,
    /// transport errors, or an uncertain SQL commit leave the attempt open.
    pub(crate) async fn record_put_returned(
        &self,
        intent: &SnapshotCopyIntent,
        effect_id: Uuid,
        outcome: &str,
    ) -> Result<(), SnapshotIntentError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, intent.tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let updated = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE module_artifact_data_snapshot_put_effects SET returned_at={},outcome={}
                WHERE tenant_id={} AND intent_id={} AND effect_id={} AND returned_at IS NULL AND reconciled_at IS NULL",
                backend.now_sql(),backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),backend.placeholder(4)),
            vec![outcome.into(),backend.uuid_value(intent.tenant_id),backend.uuid_value(intent.intent_id),backend.uuid_value(effect_id)],
        )).await.map_err(storage_error)?;
        if updated.rows_affected() != 1 {
            return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
        }
        transaction.commit().await.map_err(storage_error)
    }

    /// Record verified evidence, not a fabricated provider return. Exact
    /// replay is authorized again. This command changes no bytes or holds.
    pub async fn reconcile_put(
        &self,
        request: SnapshotPutReconciliation,
        authorizer: &dyn SnapshotPutReconciliationAuthorizer,
    ) -> Result<SnapshotPutReconciliationReceipt, SnapshotIntentError> {
        if request.tenant_id.is_nil()
            || request.effect_id.is_nil()
            || request.evidence_id.is_nil()
            || request.attestor_id.is_nil()
            || !crate::installation::valid_digest(&request.evidence_digest)
        {
            return Err(SnapshotIntentError::InvalidCommand);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, request.tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE OF effect"
        } else {
            ""
        };
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT intent.*, effect.effect_id,effect.started_at,
                effect.returned_at IS NOT NULL AS returned,
                effect.reconciled_at IS NOT NULL AS reconciled,
                effect.reconciled_at,effect.evidence_id,effect.evidence_digest,
                effect.attestor_id,effect.disposition
                FROM module_artifact_data_snapshot_put_effects effect
                JOIN module_artifact_data_snapshot_copy_intents intent
                  ON intent.tenant_id=effect.tenant_id AND intent.intent_id=effect.intent_id
                WHERE effect.tenant_id={} AND effect.effect_id={}{lock}",
                    backend.placeholder(1),
                    backend.placeholder(2)
                ),
                vec![
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.effect_id),
                ],
            ))
            .await
            .map_err(storage_error)?
            .ok_or(SnapshotIntentError::InvalidCommand)?;
        let intent = intent_from_row(&row, backend)?;
        let identity = SnapshotPutEffectIdentity {
            effect_id: request.effect_id,
            tenant_id: intent.tenant_id,
            intent_id: intent.intent_id,
            data_owner_id: intent.data_owner_id,
            namespace_instance_id: intent.namespace_instance_id,
            source_namespace_instance_id: intent.source_namespace_instance_id,
            snapshot_id: intent.snapshot_id,
            operation_id: intent.operation_id,
            operation_kind: intent.operation_kind,
            operation_request_digest: intent.operation_request_digest,
            target_storage_key: intent.target_storage_key,
            source_storage_key: row
                .try_get("", "source_storage_key")
                .map_err(storage_error)?,
            digest_sha256: intent.digest_sha256,
            size_bytes: intent.size_bytes,
            started_at: backend
                .datetime_from_row(&row, "started_at")
                .map_err(storage_error)?,
        };
        authorizer
            .authorize_reconciliation_on(&transaction, &request, &identity)
            .await?;
        let returned: bool = row.try_get("", "returned").map_err(storage_error)?;
        let reconciled: bool = row.try_get("", "reconciled").map_err(storage_error)?;
        if returned {
            return Err(SnapshotIntentError::InvalidIntentState(identity.intent_id));
        }
        let recorded_at = if reconciled {
            if backend
                .uuid_from_row(&row, "evidence_id")
                .map_err(storage_error)?
                != request.evidence_id
                || backend
                    .uuid_from_row(&row, "attestor_id")
                    .map_err(storage_error)?
                    != request.attestor_id
                || row
                    .try_get::<String>("", "evidence_digest")
                    .map_err(storage_error)?
                    != request.evidence_digest
                || row
                    .try_get::<String>("", "disposition")
                    .map_err(storage_error)?
                    != request.disposition.as_str()
            {
                return Err(SnapshotIntentError::IdempotencyConflict);
            }
            backend
                .datetime_from_row(&row, "reconciled_at")
                .map_err(storage_error)?
        } else {
            let updated = transaction.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE module_artifact_data_snapshot_put_effects
                    SET reconciled_at={},evidence_id={},evidence_digest={},attestor_id={},disposition={}
                    WHERE tenant_id={} AND effect_id={} AND returned_at IS NULL AND reconciled_at IS NULL",
                    backend.now_sql(),backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),
                    backend.placeholder(4),backend.placeholder(5),backend.placeholder(6)),
                vec![backend.uuid_value(request.evidence_id),request.evidence_digest.clone().into(),
                    backend.uuid_value(request.attestor_id),request.disposition.as_str().into(),
                    backend.uuid_value(request.tenant_id),backend.uuid_value(request.effect_id)],
            )).await.map_err(storage_error)?;
            if updated.rows_affected() != 1 {
                return Err(SnapshotIntentError::InvalidIntentState(identity.intent_id));
            }
            let receipt = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT reconciled_at FROM module_artifact_data_snapshot_put_effects
                    WHERE tenant_id={} AND effect_id={}",
                        backend.placeholder(1),
                        backend.placeholder(2)
                    ),
                    vec![
                        backend.uuid_value(request.tenant_id),
                        backend.uuid_value(request.effect_id),
                    ],
                ))
                .await
                .map_err(storage_error)?
                .ok_or(SnapshotIntentError::InvalidCommand)?;
            backend
                .datetime_from_row(&receipt, "reconciled_at")
                .map_err(storage_error)?
        };
        transaction.commit().await.map_err(storage_error)?;
        Ok(SnapshotPutReconciliationReceipt {
            attestation: request,
            recorded_at,
        })
    }

    pub(crate) async fn record_staging_receipt(
        &self,
        intent: &SnapshotCopyIntent,
    ) -> Result<(), SnapshotIntentError> {
        self.verify_bytes(intent).await?;
        let transaction = self.db.begin().await.map_err(storage_error)?;
        configure_tenant_scope(&transaction, intent.tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let allocation = private_object_key_state(
            &transaction,
            intent.tenant_id,
            intent.data_owner_id,
            intent.namespace_instance_id,
            &intent.target_storage_key,
        )
        .await
        .map_err(storage_error)?;
        if !matches!(allocation, Some((ref state, false)) if state == "reserved" || state == "published")
        {
            return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
        }
        let result = transaction.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
            "UPDATE module_artifact_data_snapshot_copy_intents SET status = CASE
               WHEN status = 'intent' THEN 'staging' ELSE status END
             WHERE tenant_id = {} AND intent_id = {} AND status IN ('intent', 'staging', 'committed')",
            backend.placeholder(1), backend.placeholder(2),
        ), vec![backend.uuid_value(intent.tenant_id), backend.uuid_value(intent.intent_id)]))
            .await.map_err(storage_error)?;
        if result.rows_affected() != 1 {
            return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
        }
        transaction.commit().await.map_err(storage_error)?;
        Ok(())
    }

    pub(crate) async fn verify_bytes(
        &self,
        intent: &SnapshotCopyIntent,
    ) -> Result<(), SnapshotIntentError> {
        crate::data_snapshot::read_verified_snapshot_object(
            &self.storage,
            &intent.target_storage_key,
            intent.size_bytes,
            &intent.digest_sha256,
        )
        .await
        .map_err(storage_error)?;
        Ok(())
    }

    /// Resume only metadata-bound, byte-verified receipts. Missing parents and
    /// uncertain publication remain retained for an authorized recovery action.
    pub async fn reconcile_stale_intents(
        &self,
        tenant_id: Uuid,
        grace_period: Duration,
    ) -> Result<ReconciledSnapshotIntentsReceipt, SnapshotIntentError> {
        if tenant_id.is_nil() {
            return Err(SnapshotIntentError::InvalidCommand);
        }
        let threshold = Utc::now()
            .checked_sub_signed(chrono::Duration::from_std(grace_period).map_err(storage_error)?)
            .ok_or(SnapshotIntentError::InvalidCommand)?;
        let transaction = self.db.begin().await.map_err(storage_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let checkpoint =
            load_scan_checkpoint_on(&transaction, tenant_id, SnapshotScanKind::CopyIntent)
                .await
                .map_err(storage_error)?;
        let mut values = vec![
            backend.uuid_value(tenant_id),
            backend.datetime_value(threshold),
        ];
        let after = if let Some(position) = checkpoint.position {
            values.push(backend.uuid_value(position.id));
            format!("AND intent_id > {}", backend.placeholder(3))
        } else {
            String::new()
        };
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT * FROM module_artifact_data_snapshot_copy_intents
                WHERE tenant_id = {} AND status IN ('intent','staging') AND created_at < {}
                {after} ORDER BY intent_id LIMIT 100",
                    backend.placeholder(1),
                    backend.placeholder(2)
                ),
                values,
            ))
            .await
            .map_err(storage_error)?;
        transaction.commit().await.map_err(storage_error)?;
        let page_len = rows.len();
        let mut receipt = ReconciledSnapshotIntentsReceipt {
            total_scanned: u64::try_from(page_len).map_err(storage_error)?,
            committed_resumed: 0,
            retained_unresolved: 0,
        };
        let mut first_error = None;
        let mut last = None;
        for row in rows {
            let id = uuid_from_row(&row, "intent_id", backend).map_err(storage_error)?;
            last = Some(ScanPosition { rank: 0, id });
            let outcome = match intent_from_row(&row, backend) {
                Ok(intent) => self.reconcile_intent(&intent).await,
                Err(error) => Err(error),
            };
            match outcome {
                Ok(true) => receipt.committed_resumed += 1,
                Ok(false) => receipt.retained_unresolved += 1,
                Err(error) => {
                    tracing::warn!(
                        tenant_id = %tenant_id, intent_id = %id,
                        "Snapshot copy reconciliation failed; intent retained"
                    );
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        let next = if page_len < 100 { None } else { last };
        advance_scan_checkpoint(
            &self.db,
            tenant_id,
            SnapshotScanKind::CopyIntent,
            &checkpoint,
            next,
        )
        .await
        .map_err(storage_error)?;
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(receipt)
    }

    async fn reconcile_intent(
        &self,
        intent: &SnapshotCopyIntent,
    ) -> Result<bool, SnapshotIntentError> {
        let transaction = self.db.begin().await.map_err(storage_error)?;
        configure_tenant_scope(&transaction, intent.tenant_id)
            .await
            .map_err(storage_error)?;
        if !intent_metadata_committed(&transaction, intent).await? {
            transaction.commit().await.map_err(storage_error)?;
            return Ok(false);
        }
        transaction.commit().await.map_err(storage_error)?;
        // Do not hold a database transaction open for a remote read. The
        // committing helper independently rechecks the exact parent and key.
        self.verify_bytes(intent).await?;
        let transaction = self.db.begin().await.map_err(storage_error)?;
        configure_tenant_scope(&transaction, intent.tenant_id)
            .await
            .map_err(storage_error)?;
        mark_copy_intent_committed_on(&transaction, intent).await?;
        transaction.commit().await.map_err(storage_error)?;
        Ok(true)
    }
}

async fn source_metadata_matches<C: ConnectionTrait>(
    db: &C,
    request: &SnapshotCopyRequest<'_>,
) -> Result<bool, SnapshotIntentError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(storage_error)?;
    let (sql, values) = match request.operation_kind {
        SnapshotCopyKind::Snapshot => (
            "SELECT 1 FROM module_artifact_data_snapshot_objects object
             JOIN module_artifact_data_snapshots snapshot ON snapshot.tenant_id = object.tenant_id
              AND snapshot.snapshot_id = object.snapshot_id
             JOIN module_artifact_data_namespaces namespace ON namespace.tenant_id = snapshot.tenant_id
              AND namespace.data_owner_id = snapshot.data_owner_id
              AND namespace.namespace_instance_id = snapshot.namespace_instance_id
             WHERE object.tenant_id = {1} AND object.snapshot_id = {2} AND object.object_name = {3}
              AND object.source_storage_key = {4} AND object.digest_sha256 = {5} AND object.size_bytes = {6}
              AND object.content_type = {7}
              AND snapshot.data_owner_id = {8} AND snapshot.namespace_instance_id = {9}
              AND snapshot.request_digest = {10} AND namespace.data_contract_digest = {11}
              AND snapshot.status IN ('staging', 'ready')",
            vec![
                backend.uuid_value(request.source_scope.tenant_id),
                backend.uuid_value(request.snapshot_id),
                request.object.name.clone().into(),
                request.source_storage_key.to_owned().into(),
                request.object.digest_sha256.clone().into(),
                revision_value(request.object.size_bytes).map_err(storage_error)?,
                request.object.content_type.clone().into(),
                backend.uuid_value(request.source_scope.data_owner_id),
                backend.uuid_value(request.source_scope.namespace_instance_id),
                request.operation_request_digest.to_owned().into(),
                request.source_scope.data_contract_digest.clone().into(),
            ],
        ),
        SnapshotCopyKind::Restore => (
            "SELECT 1 FROM module_artifact_data_snapshot_objects object
             JOIN module_artifact_data_snapshots snapshot ON snapshot.tenant_id = object.tenant_id
              AND snapshot.snapshot_id = object.snapshot_id
             JOIN module_artifact_data_namespaces namespace ON namespace.tenant_id = snapshot.tenant_id
              AND namespace.data_owner_id = snapshot.data_owner_id
              AND namespace.namespace_instance_id = snapshot.namespace_instance_id
             WHERE object.tenant_id = {1} AND object.snapshot_id = {2} AND object.object_name = {3}
              AND object.snapshot_storage_key = {4} AND object.digest_sha256 = {5} AND object.size_bytes = {6}
              AND object.content_type = {7}
              AND snapshot.data_owner_id = {8} AND snapshot.namespace_instance_id = {9}
              AND namespace.data_contract_digest = {10} AND snapshot.status = 'ready'",
            vec![
                backend.uuid_value(request.source_scope.tenant_id),
                backend.uuid_value(request.snapshot_id),
                request.object.name.clone().into(),
                request.source_storage_key.to_owned().into(),
                request.object.digest_sha256.clone().into(),
                revision_value(request.object.size_bytes).map_err(storage_error)?,
                request.object.content_type.clone().into(),
                backend.uuid_value(request.source_scope.data_owner_id),
                backend.uuid_value(request.source_scope.namespace_instance_id),
                request.source_scope.data_contract_digest.clone().into(),
            ],
        ),
    };
    let mut sql = sql.to_owned();
    for index in 1..=values.len() {
        sql = sql.replace(&format!("{{{index}}}"), &backend.placeholder(index));
    }
    Ok(db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await
        .map_err(storage_error)?
        .is_some())
}

async fn intent_metadata_committed<C: ConnectionTrait>(
    db: &C,
    intent: &SnapshotCopyIntent,
) -> Result<bool, SnapshotIntentError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(storage_error)?;
    let sql = match intent.operation_kind {
        SnapshotCopyKind::Snapshot =>
            "SELECT 1 FROM module_artifact_data_snapshot_objects object
             JOIN module_artifact_data_snapshots snapshot ON snapshot.tenant_id = object.tenant_id
              AND snapshot.snapshot_id = object.snapshot_id
             WHERE object.tenant_id = {1} AND object.snapshot_id = {2} AND object.object_name = {3}
              AND object.snapshot_storage_key = {4} AND object.digest_sha256 = {5} AND object.size_bytes = {6}
              AND snapshot.data_owner_id = {7} AND snapshot.namespace_instance_id = {8}
              AND snapshot.namespace_instance_id = {10}
              AND snapshot.request_digest = {9} AND snapshot.status IN ('staging', 'ready')",
        SnapshotCopyKind::Restore =>
            "SELECT 1 FROM module_artifact_data_objects object
             JOIN module_artifact_data_restore_operations operation ON operation.tenant_id = object.tenant_id
              AND operation.data_owner_id = object.data_owner_id
              AND operation.namespace_instance_id = object.namespace_instance_id
             WHERE object.tenant_id = {1} AND operation.snapshot_id = {2} AND object.object_name = {3}
              AND object.storage_key = {4} AND object.digest_sha256 = {5} AND object.size_bytes = {6}
              AND object.data_owner_id = {7} AND object.namespace_instance_id = {8}
              AND operation.request_digest = {9} AND operation.idempotency_key = {10}",
    };
    let mut sql = sql.to_owned();
    for index in 1..=10 {
        sql = sql.replace(&format!("{{{index}}}"), &backend.placeholder(index));
    }
    let mut values = vec![
        backend.uuid_value(intent.tenant_id),
        backend.uuid_value(intent.snapshot_id),
        intent.object_name.clone().into(),
        intent.target_storage_key.clone().into(),
        intent.digest_sha256.clone().into(),
        revision_value(intent.size_bytes).map_err(storage_error)?,
        backend.uuid_value(intent.data_owner_id),
        backend.uuid_value(intent.namespace_instance_id),
        intent.operation_request_digest.clone().into(),
    ];
    if intent.operation_kind == SnapshotCopyKind::Restore {
        values.push(backend.uuid_value(intent.operation_id));
    } else {
        values.push(backend.uuid_value(intent.source_namespace_instance_id));
    }
    Ok(db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await
        .map_err(storage_error)?
        .is_some())
}

fn intent_from_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<SnapshotCopyIntent, SnapshotIntentError> {
    let size: i64 = row.try_get("", "size_bytes").map_err(storage_error)?;
    let kind: String = row.try_get("", "operation_kind").map_err(storage_error)?;
    let status: String = row.try_get("", "status").map_err(storage_error)?;
    if !matches!(status.as_str(), "intent" | "staging" | "committed") {
        return Err(SnapshotIntentError::InvalidCommand);
    }
    Ok(SnapshotCopyIntent {
        intent_id: uuid_from_row(row, "intent_id", backend).map_err(storage_error)?,
        tenant_id: uuid_from_row(row, "tenant_id", backend).map_err(storage_error)?,
        data_owner_id: uuid_from_row(row, "data_owner_id", backend).map_err(storage_error)?,
        namespace_instance_id: uuid_from_row(row, "namespace_instance_id", backend)
            .map_err(storage_error)?,
        snapshot_id: uuid_from_row(row, "snapshot_id", backend).map_err(storage_error)?,
        operation_id: uuid_from_row(row, "operation_id", backend).map_err(storage_error)?,
        source_namespace_instance_id: uuid_from_row(row, "source_namespace_instance_id", backend)
            .map_err(storage_error)?,
        operation_kind: match kind.as_str() {
            "snapshot" => SnapshotCopyKind::Snapshot,
            "restore" => SnapshotCopyKind::Restore,
            _ => return Err(SnapshotIntentError::InvalidCommand),
        },
        status,
        operation_request_digest: row
            .try_get("", "operation_request_digest")
            .map_err(storage_error)?,
        object_name: row.try_get("", "object_name").map_err(storage_error)?,
        target_storage_key: row
            .try_get("", "target_storage_key")
            .map_err(storage_error)?,
        digest_sha256: row.try_get("", "digest_sha256").map_err(storage_error)?,
        size_bytes: u64::try_from(size).map_err(storage_error)?,
    })
}

pub(crate) async fn mark_copy_intent_committed_on<C: ConnectionTrait>(
    db: &C,
    intent: &SnapshotCopyIntent,
) -> Result<(), SnapshotIntentError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(storage_error)?;
    let unresolved = db.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT 1 FROM module_artifact_data_snapshot_put_effects
            WHERE tenant_id={} AND intent_id={} AND returned_at IS NULL AND reconciled_at IS NULL LIMIT 1",
            backend.placeholder(1),backend.placeholder(2)),
        vec![backend.uuid_value(intent.tenant_id),backend.uuid_value(intent.intent_id)],
    )).await.map_err(storage_error)?;
    if unresolved.is_some() {
        return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
    }
    if !intent_metadata_committed(db, intent).await? {
        return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
    }
    // Recovery may find metadata committed while the durable intent is still
    // at its initial state. Advance through staging before committing; the
    // database guard intentionally forbids an intent -> committed shortcut.
    db.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "UPDATE module_artifact_data_snapshot_copy_intents SET status = 'staging'
             WHERE tenant_id = {} AND intent_id = {} AND target_storage_key = {}
               AND status = 'intent'",
            backend.placeholder(1),
            backend.placeholder(2),
            backend.placeholder(3),
        ),
        vec![
            backend.uuid_value(intent.tenant_id),
            backend.uuid_value(intent.intent_id),
            intent.target_storage_key.clone().into(),
        ],
    ))
    .await
    .map_err(storage_error)?;
    publish_private_object_key_idempotent(
        db,
        intent.tenant_id,
        intent.data_owner_id,
        intent.namespace_instance_id,
        &intent.target_storage_key,
    )
    .await
    .map_err(storage_error)?;
    let updated = db
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_data_snapshot_copy_intents SET status = 'committed',
         committed_at = COALESCE(committed_at, {}) WHERE tenant_id = {} AND intent_id = {}
         AND target_storage_key = {} AND status IN ('staging', 'committed')",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
            ),
            vec![
                Utc::now().into(),
                backend.uuid_value(intent.tenant_id),
                backend.uuid_value(intent.intent_id),
                intent.target_storage_key.clone().into(),
            ],
        ))
        .await
        .map_err(storage_error)?;
    if updated.rows_affected() != 1 {
        return Err(SnapshotIntentError::InvalidIntentState(intent.intent_id));
    }
    Ok(())
}

fn storage_error(error: impl std::fmt::Display) -> SnapshotIntentError {
    SnapshotIntentError::Storage(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_snapshot_scan::{SnapshotScanKind, load_scan_checkpoint_on};

    #[tokio::test]
    async fn stale_intent_scan_advances_after_unresolved_and_failed_entries() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite");
        let backend = SupportedBackend::Sqlite;
        for sql in [
            "CREATE TABLE module_artifact_data_snapshot_scan_cursors (
                tenant_id TEXT, scan_kind TEXT, revision BIGINT,
                after_rank INTEGER, after_id TEXT, PRIMARY KEY (tenant_id, scan_kind)
            )",
            "CREATE TABLE module_artifact_data_snapshot_copy_intents (
                intent_id TEXT PRIMARY KEY, tenant_id TEXT, data_owner_id TEXT,
                namespace_instance_id TEXT, source_namespace_instance_id TEXT,
                snapshot_id TEXT, operation_id TEXT, operation_kind TEXT,
                status TEXT, operation_request_digest TEXT, object_name TEXT,
                target_storage_key TEXT, digest_sha256 TEXT, size_bytes INTEGER,
                created_at TEXT
            )",
            "CREATE TABLE module_artifact_data_snapshot_objects (
                tenant_id TEXT, snapshot_id TEXT, object_name TEXT,
                snapshot_storage_key TEXT, digest_sha256 TEXT, size_bytes INTEGER
            )",
            "CREATE TABLE module_artifact_data_snapshots (
                tenant_id TEXT, snapshot_id TEXT, data_owner_id TEXT,
                namespace_instance_id TEXT, request_digest TEXT, status TEXT
            )",
        ] {
            db.execute_raw(Statement::from_string(backend.db_backend(), sql))
                .await
                .expect("fixture schema");
        }
        let tenant_id = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let namespace = Uuid::new_v4();
        let snapshot = Uuid::new_v4();
        let operation = Uuid::new_v4();
        let created_at = Utc::now() - chrono::Duration::days(1);
        for n in 1..=101_u128 {
            db.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                "INSERT INTO module_artifact_data_snapshot_copy_intents
                 VALUES (?1,?2,?3,?4,?4,?5,?6,?7,'intent','digest','object','private/test','digest',1,?8)",
                vec![
                    backend.uuid_value(Uuid::from_u128(n)),
                    backend.uuid_value(tenant_id), backend.uuid_value(owner),
                    backend.uuid_value(namespace), backend.uuid_value(snapshot),
                    backend.uuid_value(operation),
                    if n == 1 { "invalid" } else { "snapshot" }.into(),
                    backend.datetime_value(created_at),
                ],
            )).await.expect("fixture intent");
        }
        let service =
            ArtifactDataSnapshotIntentService::new(db.clone(), StorageRuntime::in_memory());
        // The malformed first intent fails closed; the remaining 99 rows lack
        // parents and stay unresolved. The durable checkpoint still advances.
        assert!(matches!(
            service
                .reconcile_stale_intents(tenant_id, Duration::ZERO)
                .await,
            Err(SnapshotIntentError::InvalidCommand)
        ));
        let checkpoint = load_scan_checkpoint_on(&db, tenant_id, SnapshotScanKind::CopyIntent)
            .await
            .expect("saved cursor");
        assert_eq!(
            checkpoint.position,
            Some(ScanPosition {
                rank: 0,
                id: Uuid::from_u128(100)
            })
        );
        assert!(
            load_scan_checkpoint_on(&db, other_tenant, SnapshotScanKind::CopyIntent)
                .await
                .expect("foreign cursor")
                .position
                .is_none()
        );
        assert!(
            load_scan_checkpoint_on(&db, tenant_id, SnapshotScanKind::Collection)
                .await
                .expect("separate cursor")
                .position
                .is_none()
        );
        let tail = service
            .reconcile_stale_intents(tenant_id, Duration::ZERO)
            .await
            .expect("tail page");
        assert_eq!(tail.total_scanned, 1);
        assert_eq!(tail.retained_unresolved, 1);
        assert_eq!(tail.committed_resumed, 0);
        assert!(
            load_scan_checkpoint_on(&db, tenant_id, SnapshotScanKind::CopyIntent)
                .await
                .expect("wrapped cursor")
                .position
                .is_none()
        );
        assert!(
            service
                .reconcile_stale_intents(tenant_id, Duration::ZERO)
                .await
                .is_err()
        );
    }
}
