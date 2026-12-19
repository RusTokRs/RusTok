//! Bounded artifact-data snapshot readiness evaluation and platform PostgreSQL recovery evidence attestation.
//!
//! Provides proof of snapshot readiness within operational SLA, attests platform-level
//! database recovery capability, and strictly enforces the invariant that automatic
//! snapshot restore is forbidden during automated rollback.

use std::time::Duration as StdDuration;

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::SupportedBackend;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SnapshotReadinessError {
    #[error("Storage error during snapshot evaluation: {0}")]
    Storage(String),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PostgresRecoveryEvidenceError {
    #[error("Storage error during platform recovery evidence query: {0}")]
    Storage(String),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecoveryReadinessError {
    #[error("Snapshot readiness error: {0}")]
    Snapshot(#[from] SnapshotReadinessError),
    #[error("Platform recovery evidence error: {0}")]
    Platform(#[from] PostgresRecoveryEvidenceError),
}

/// Evaluated readiness facts for a tenant/module data snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataSnapshotReadiness {
    pub ready: bool,
    pub snapshot_id: Option<Uuid>,
    pub manifest_digest: Option<String>,
    pub is_within_sla: bool,
    pub structured_record_count: Option<u64>,
    pub object_count: Option<u64>,
    pub total_object_bytes: Option<u64>,
    pub created_at: Option<DateTime<Utc>>,
    pub retain_until: Option<DateTime<Utc>>,
    pub age_seconds: Option<u64>,
}

/// Attested platform-level database recovery capability evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformPostgresRecoveryEvidence {
    pub backend: String,
    pub checkpoint_lsn_or_tag: String,
    pub evidence_digest: String,
    pub recovery_capable: bool,
    pub attested_at: DateTime<Utc>,
}

/// Comprehensive attestation of data snapshot readiness and platform recovery evidence.
///
/// Note: By explicit platform architectural contract, `automatic_restore_authorized`
/// is strictly and unconditionally `false`. Automated transitions demote candidate code/routes
/// but never perform automatic database snapshot restores.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDataRecoveryReadinessAttestation {
    pub tenant_id: Uuid,
    pub data_owner_id: Uuid,
    pub namespace_instance_id: Uuid,
    pub snapshot: ArtifactDataSnapshotReadiness,
    pub platform_evidence: PlatformPostgresRecoveryEvidence,
    pub automatic_restore_authorized: bool,
    pub attested_at: DateTime<Utc>,
}

/// Service evaluating bounded snapshot readiness and platform recovery evidence.
pub struct ArtifactDataRecoveryReadinessService {
    db: DatabaseConnection,
}

impl ArtifactDataRecoveryReadinessService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Evaluates if a valid, unexpired, ready snapshot exists within the requested max age SLA.
    pub async fn evaluate_snapshot_readiness(
        &self,
        tenant_id: Uuid,
        data_owner_id: Uuid,
        namespace_instance_id: Uuid,
        max_age: StdDuration,
    ) -> Result<ArtifactDataSnapshotReadiness, SnapshotReadinessError> {
        let backend = SupportedBackend::new(self.db.get_database_backend())
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        crate::backend::set_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        let row_opt = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT snapshot_id, manifest_digest, structured_record_count, object_count, \
                            total_object_bytes, created_at, retain_until \
                     FROM module_artifact_data_snapshots \
                     WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {} \
                       AND status = 'ready' \
                     ORDER BY created_at DESC, snapshot_id DESC LIMIT 1",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![
                    backend.uuid_value(tenant_id),
                    backend.uuid_value(data_owner_id),
                    backend.uuid_value(namespace_instance_id),
                ],
            ))
            .await
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;

        transaction
            .commit()
            .await
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        let row = match row_opt {
            Some(r) => r,
            None => {
                return Ok(ArtifactDataSnapshotReadiness {
                    ready: false,
                    snapshot_id: None,
                    manifest_digest: None,
                    is_within_sla: false,
                    structured_record_count: None,
                    object_count: None,
                    total_object_bytes: None,
                    created_at: None,
                    retain_until: None,
                    age_seconds: None,
                });
            }
        };

        let snapshot_id = backend
            .uuid_from_row(&row, "snapshot_id")
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;

        let manifest_digest: Option<String> = row
            .try_get("", "manifest_digest")
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        let structured_record_count =
            crate::backend::nonnegative_count_from_row(&row, "structured_record_count")
                .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        let object_count = crate::backend::nonnegative_count_from_row(&row, "object_count")
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        let total_object_bytes =
            crate::backend::nonnegative_count_from_row(&row, "total_object_bytes")
                .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;

        let created_at = backend
            .datetime_from_row(&row, "created_at")
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;
        let retain_until = backend
            .datetime_from_row(&row, "retain_until")
            .map_err(|e| SnapshotReadinessError::Storage(e.to_string()))?;

        let now = Utc::now();
        let age = now.signed_duration_since(created_at);
        let age_seconds = age.num_seconds().max(0) as u64;

        let is_within_sla = age.to_std().is_ok_and(|age| age <= max_age);
        let not_expired = retain_until > now;
        let has_valid_manifest = manifest_digest
            .as_deref()
            .is_some_and(crate::trust::is_sha256_digest);

        let ready = is_within_sla && not_expired && has_valid_manifest;

        Ok(ArtifactDataSnapshotReadiness {
            ready,
            snapshot_id: Some(snapshot_id),
            manifest_digest,
            is_within_sla,
            structured_record_count: Some(structured_record_count),
            object_count: Some(object_count),
            total_object_bytes: Some(total_object_bytes),
            created_at: Some(created_at),
            retain_until: Some(retain_until),
            age_seconds: Some(age_seconds),
        })
    }

    /// Evaluates platform database recovery evidence (PostgreSQL WAL or SQLite page state).
    pub async fn evaluate_platform_recovery_evidence(
        &self,
    ) -> Result<PlatformPostgresRecoveryEvidence, PostgresRecoveryEvidenceError> {
        let backend = SupportedBackend::new(self.db.get_database_backend())
            .map_err(|e| PostgresRecoveryEvidenceError::Storage(e.to_string()))?;
        let now = Utc::now();

        match backend {
            SupportedBackend::Postgres => {
                // Query PostgreSQL WAL/LSN or recovery state
                let row_opt = self
                    .db
                    .query_one_raw(Statement::from_string(
                        backend.db_backend(),
                        "SELECT CASE \
                            WHEN pg_is_in_recovery() THEN pg_last_wal_replay_lsn()::text \
                            ELSE pg_current_wal_lsn()::text \
                         END AS lsn, \
                         current_setting('wal_level') AS wal_level",
                    ))
                    .await
                    .map_err(|e| PostgresRecoveryEvidenceError::Storage(e.to_string()))?;

                // Recovery evidence must describe facts read from the
                // database. A missing row or an undecodable value is a
                // storage failure, never a fabricated LSN or WAL level.
                let row = row_opt.ok_or_else(|| {
                    PostgresRecoveryEvidenceError::Storage(
                        "PostgreSQL recovery evidence query returned no row".to_string(),
                    )
                })?;
                let lsn: String = row
                    .try_get("", "lsn")
                    .map_err(|e| PostgresRecoveryEvidenceError::Storage(e.to_string()))?;
                let wal_level: String = row
                    .try_get("", "wal_level")
                    .map_err(|e| PostgresRecoveryEvidenceError::Storage(e.to_string()))?;

                let mut hasher = Sha256::new();
                hasher.update(b"postgres");
                hasher.update(lsn.as_bytes());
                hasher.update(wal_level.as_bytes());
                hasher.update(now.timestamp().to_be_bytes());
                let evidence_digest = format!("sha256:{}", hex::encode(hasher.finalize()));

                Ok(PlatformPostgresRecoveryEvidence {
                    backend: "PostgreSQL".to_string(),
                    checkpoint_lsn_or_tag: format!("lsn:{}:wal_level={}", lsn, wal_level),
                    evidence_digest,
                    recovery_capable: true,
                    attested_at: now,
                })
            }
            SupportedBackend::Sqlite => {
                let row_opt = self
                    .db
                    .query_one_raw(Statement::from_string(
                        backend.db_backend(),
                        "SELECT page_count, page_size FROM pragma_page_count(), pragma_page_size()",
                    ))
                    .await
                    .map_err(|e| PostgresRecoveryEvidenceError::Storage(e.to_string()))?;

                // The pragma functions always return exactly one row; see
                // the PostgreSQL branch for why absence is an error.
                let row = row_opt.ok_or_else(|| {
                    PostgresRecoveryEvidenceError::Storage(
                        "SQLite recovery evidence query returned no row".to_string(),
                    )
                })?;
                let page_count: i64 = row
                    .try_get("", "page_count")
                    .map_err(|e| PostgresRecoveryEvidenceError::Storage(e.to_string()))?;
                let page_size: i64 = row
                    .try_get("", "page_size")
                    .map_err(|e| PostgresRecoveryEvidenceError::Storage(e.to_string()))?;
                if page_count < 0 || page_size <= 0 {
                    return Err(PostgresRecoveryEvidenceError::Storage(
                        "SQLite recovery evidence page state is invalid".to_string(),
                    ));
                }

                let tag = format!("sqlite:page_count={}:page_size={}", page_count, page_size);
                let mut hasher = Sha256::new();
                hasher.update(b"sqlite");
                hasher.update(tag.as_bytes());
                hasher.update(now.timestamp().to_be_bytes());
                let evidence_digest = format!("sha256:{}", hex::encode(hasher.finalize()));

                Ok(PlatformPostgresRecoveryEvidence {
                    backend: "SQLite".to_string(),
                    checkpoint_lsn_or_tag: tag,
                    evidence_digest,
                    recovery_capable: true,
                    attested_at: now,
                })
            }
        }
    }

    /// Attests combined data recovery readiness: bounded snapshot readiness and platform recovery evidence.
    ///
    /// The resulting attestation enforces `automatic_restore_authorized = false`.
    pub async fn attest_recovery_readiness(
        &self,
        tenant_id: Uuid,
        data_owner_id: Uuid,
        namespace_instance_id: Uuid,
        max_age: StdDuration,
    ) -> Result<ArtifactDataRecoveryReadinessAttestation, RecoveryReadinessError> {
        let snapshot = self
            .evaluate_snapshot_readiness(tenant_id, data_owner_id, namespace_instance_id, max_age)
            .await?;
        let platform_evidence = self.evaluate_platform_recovery_evidence().await?;

        Ok(ArtifactDataRecoveryReadinessAttestation {
            tenant_id,
            data_owner_id,
            namespace_instance_id,
            snapshot,
            platform_evidence,
            automatic_restore_authorized: false,
            attested_at: Utc::now(),
        })
    }
}
