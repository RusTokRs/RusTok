//! Owner-side admission for immutable physical CAS generations.
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, Statement};
use uuid::Uuid;

use crate::backend::SupportedBackend;

use super::super::blob_gc::ArtifactBlobGcCandidateState;
use super::super::error::ModuleInstallationError;
use super::super::types::StagedArtifactBlob;
use super::SeaOrmArtifactInstallationStore;
use super::blob_gc::{load_blob_gc_candidate, lock_blob_gc_revision};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlobGeneration {
    pub(crate) id: Uuid,
    pub(crate) storage_key: String,
}

/// Verified preparation evidence; not permission to serve or delete bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyBlobCopyReceipt {
    pub digest: String,
    pub generation_id: Uuid,
    pub size_bytes: u64,
    pub verified_at: DateTime<Utc>,
}

pub(crate) enum LegacyBlobCopyAdmission {
    Allocate(BlobGeneration),
    Prepared(LegacyBlobCopyReceipt),
}

pub(crate) struct BlobGenerationReservation {
    pub(crate) generation: BlobGeneration,
    pub(crate) allocated: bool,
    lease: (DateTime<Utc>, DateTime<Utc>),
    stage_id: Uuid,
    digest: String,
}

fn store_error(error: impl std::fmt::Display) -> ModuleInstallationError {
    ModuleInstallationError::Store(error.to_string())
}

fn conflict() -> ModuleInstallationError {
    ModuleInstallationError::AdmissionRevisionConflict(
        "artifact generation publication reservation is missing, expired or changed".into(),
    )
}

async fn live_lease<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    staged: &StagedArtifactBlob,
    now: DateTime<Utc>,
) -> Result<(DateTime<Utc>, DateTime<Utc>), ModuleInstallationError> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT reserved_at, expires_at FROM module_artifact_blob_publication_reservations
             WHERE stage_id={} AND digest={} AND reserved_at<={} AND expires_at>{}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
            ),
            vec![
                backend.uuid_value(staged.stage_id),
                staged.digest.clone().into(),
                backend.datetime_value(now),
                backend.datetime_value(now),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(conflict)?;
    Ok((
        backend
            .datetime_from_row(&row, "reserved_at")
            .map_err(store_error)?,
        backend
            .datetime_from_row(&row, "expires_at")
            .map_err(store_error)?,
    ))
}

pub(super) async fn active_generation_on<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<Option<BlobGeneration>, ModuleInstallationError> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT generation_id, storage_key FROM module_artifact_blob_generations
             WHERE digest={} AND state='published'",
                backend.placeholder(1),
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(store_error)?;
    row.map(|row| {
        Ok(BlobGeneration {
            id: backend
                .uuid_from_row(&row, "generation_id")
                .map_err(store_error)?,
            storage_key: row.try_get("", "storage_key").map_err(store_error)?,
        })
    })
    .transpose()
}

async fn require_no_delete_claim<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<(), ModuleInstallationError> {
    if let Some(candidate) = load_blob_gc_candidate(db, backend, digest, true).await?
        && candidate.state == ArtifactBlobGcCandidateState::Deleting
    {
        return Err(conflict());
    }
    Ok(())
}

impl SeaOrmArtifactInstallationStore {
    pub(crate) async fn reserve_blob_generation(
        &self,
        staged: &StagedArtifactBlob,
        storage_key: &str,
    ) -> Result<BlobGenerationReservation, ModuleInstallationError> {
        if staged.stage_id.is_nil()
            || !crate::installation::valid_digest(&staged.digest)
            || storage_key
                != format!(
                    "module-artifact/objects/platform/generations/{}",
                    staged.stage_id
                )
        {
            return Err(conflict());
        }
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, &staged.digest).await?;
        require_no_delete_claim(&transaction, backend, &staged.digest).await?;
        let lease = live_lease(&transaction, backend, staged, self.infrastructure_now()).await?;
        let (generation, allocated) = if let Some(active) =
            active_generation_on(&transaction, backend, &staged.digest).await?
        {
            (active, false)
        } else {
            // A stage is a one-shot allocation identity, not a reusable
            // write lease. Even an ambiguous INSERT or PUT never permits
            // another create at that physical key.
            let generation = BlobGeneration {
                id: staged.stage_id,
                storage_key: storage_key.to_owned(),
            };
            let inserted = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO module_artifact_blob_generations
                         (generation_id,digest,storage_key,state) VALUES ({},{},{},'reserved')",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                    ),
                    vec![
                        backend.uuid_value(generation.id),
                        staged.digest.clone().into(),
                        generation.storage_key.clone().into(),
                    ],
                ))
                .await
                .map_err(store_error)?;
            if inserted.rows_affected() != 1 {
                return Err(conflict());
            }
            (generation, true)
        };
        transaction.commit().await.map_err(store_error)?;
        Ok(BlobGenerationReservation {
            generation,
            allocated,
            lease,
            stage_id: staged.stage_id,
            digest: staged.digest.clone(),
        })
    }

    /// The caller verifies the exact physical bytes outside SQL first.
    /// A concurrent publisher may win; the losing allocation remains
    /// reserved and must never be reused or collected on lease expiry.
    pub(crate) async fn publish_blob_generation(
        &self,
        staged: &StagedArtifactBlob,
        reservation: &BlobGenerationReservation,
    ) -> Result<BlobGeneration, ModuleInstallationError> {
        if reservation.stage_id != staged.stage_id || reservation.digest != staged.digest {
            return Err(conflict());
        }
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, &staged.digest).await?;
        require_no_delete_claim(&transaction, backend, &staged.digest).await?;
        if live_lease(&transaction, backend, staged, self.infrastructure_now()).await?
            != reservation.lease
        {
            return Err(conflict());
        }
        let active = if let Some(active) =
            active_generation_on(&transaction, backend, &staged.digest).await?
        {
            if !reservation.allocated && active != reservation.generation {
                return Err(conflict());
            }
            active
        } else {
            if !reservation.allocated || reservation.generation.id != staged.stage_id {
                return Err(conflict());
            }
            let updated = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "UPDATE module_artifact_blob_generations SET state='published'
                     WHERE generation_id={} AND digest={} AND storage_key={} AND state='reserved'",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                    ),
                    vec![
                        backend.uuid_value(staged.stage_id),
                        staged.digest.clone().into(),
                        reservation.generation.storage_key.clone().into(),
                    ],
                ))
                .await
                .map_err(store_error)?;
            if updated.rows_affected() != 1 {
                return Err(conflict());
            }
            reservation.generation.clone()
        };
        transaction.commit().await.map_err(store_error)?;
        Ok(active)
    }

    pub(crate) async fn active_blob_generation(
        &self,
        digest: &str,
    ) -> Result<Option<BlobGeneration>, ModuleInstallationError> {
        if !crate::installation::valid_digest(digest) {
            return Err(conflict());
        }
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        let active = active_generation_on(&transaction, backend, digest).await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(active)
    }
}

async fn prepared_legacy_blob_copy_on<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<Option<LegacyBlobCopyReceipt>, ModuleInstallationError> {
    let row = db.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT attempt.generation_id,attempt.size_bytes,attempt.verified_at,g.storage_key,g.state,g.digest AS generation_digest
             FROM module_artifact_blob_cutover_copies attempt
             LEFT JOIN module_artifact_blob_generations g ON g.generation_id=attempt.generation_id
             WHERE attempt.digest={} AND attempt.verified_at IS NOT NULL",
            backend.placeholder(1),
        ),
        vec![digest.into()],
    )).await.map_err(store_error)?;
    row.map(|row| {
        let generation_id = backend
            .uuid_from_row(&row, "generation_id")
            .map_err(store_error)?;
        let key: String = row.try_get("", "storage_key").map_err(store_error)?;
        let state: String = row.try_get("", "state").map_err(store_error)?;
        let generation_digest: String =
            row.try_get("", "generation_digest").map_err(store_error)?;
        if state != "reserved"
            || generation_digest != digest
            || key != format!("module-artifact/objects/platform/generations/{generation_id}")
        {
            return Err(store_error(
                "legacy CAS copy no longer has its exact reserved allocation",
            ));
        }
        let size: i64 = row.try_get("", "size_bytes").map_err(store_error)?;
        Ok(LegacyBlobCopyReceipt {
            digest: digest.to_owned(),
            generation_id,
            size_bytes: u64::try_from(size).map_err(store_error)?,
            verified_at: backend
                .datetime_from_row(&row, "verified_at")
                .map_err(store_error)?,
        })
    })
    .transpose()
}

async fn require_legacy_copy_admission<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<(), ModuleInstallationError> {
    require_no_delete_claim(db, backend, digest).await?;
    if active_generation_on(db, backend, digest).await?.is_some() {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "legacy CAS preparation cannot run against an active physical generation".into(),
        ));
    }
    Ok(())
}

impl SeaOrmArtifactInstallationStore {
    /// Commit a one-shot, non-serving allocation before any external write.
    /// A failed or ambiguous attempt remains recorded; a retry uses a fresh
    /// identity, never the old storage key.
    pub(crate) async fn reserve_legacy_blob_copy(
        &self,
        digest: &str,
        size_bytes: u64,
    ) -> Result<LegacyBlobCopyAdmission, ModuleInstallationError> {
        if !crate::installation::valid_digest(digest) {
            return Err(store_error("invalid legacy CAS copy identity"));
        }
        let size = i64::try_from(size_bytes).map_err(store_error)?;
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, digest).await?;
        require_legacy_copy_admission(&transaction, backend, digest).await?;
        if let Some(receipt) = prepared_legacy_blob_copy_on(&transaction, backend, digest).await? {
            if receipt.size_bytes != size_bytes {
                return Err(store_error(
                    "legacy CAS source size differs from prepared copy",
                ));
            }
            transaction.commit().await.map_err(store_error)?;
            return Ok(LegacyBlobCopyAdmission::Prepared(receipt));
        }
        let generation_id = self.infrastructure.new_id();
        if generation_id.is_nil() {
            return Err(store_error("nil legacy CAS copy allocation"));
        }
        let generation = BlobGeneration {
            id: generation_id,
            storage_key: format!("module-artifact/objects/platform/generations/{generation_id}"),
        };
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_blob_generations
                 (generation_id,digest,storage_key,state) VALUES ({},{},{},'reserved')",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![
                    backend.uuid_value(generation_id),
                    digest.into(),
                    generation.storage_key.clone().into(),
                ],
            ))
            .await
            .map_err(store_error)?;
        if inserted.rows_affected() != 1 {
            return Err(store_error(
                "legacy CAS generation allocation was not recorded",
            ));
        }
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_blob_cutover_copies
                 (generation_id,digest,size_bytes,reserved_at,verified_at)
                 VALUES ({},{},{},{},NULL)",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(generation_id),
                    digest.into(),
                    size.into(),
                    backend.datetime_value(self.infrastructure_now()),
                ],
            ))
            .await
            .map_err(store_error)?;
        if inserted.rows_affected() != 1 {
            return Err(store_error("legacy CAS copy attempt was not recorded"));
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(LegacyBlobCopyAdmission::Allocate(generation))
    }

    /// The caller has successfully created and rehashed this exact physical
    /// key. Only one verified copy is selected per digest; losing attempts
    /// remain reserved and cannot authorize deletion or publication.
    pub(crate) async fn record_legacy_blob_copy(
        &self,
        digest: &str,
        generation: &BlobGeneration,
        size_bytes: u64,
    ) -> Result<LegacyBlobCopyReceipt, ModuleInstallationError> {
        if generation.id.is_nil()
            || !crate::installation::valid_digest(digest)
            || generation.storage_key
                != format!(
                    "module-artifact/objects/platform/generations/{}",
                    generation.id
                )
        {
            return Err(store_error("invalid legacy CAS copy completion identity"));
        }
        let size = i64::try_from(size_bytes).map_err(store_error)?;
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, digest).await?;
        require_legacy_copy_admission(&transaction, backend, digest).await?;
        let attempt = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 FROM module_artifact_blob_cutover_copies attempt
                 JOIN module_artifact_blob_generations g ON g.generation_id=attempt.generation_id
                 WHERE attempt.generation_id={} AND attempt.digest={} AND attempt.size_bytes={}
                   AND g.digest=attempt.digest AND g.storage_key={} AND g.state='reserved'",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(generation.id),
                    digest.into(),
                    size.into(),
                    generation.storage_key.clone().into(),
                ],
            ))
            .await
            .map_err(store_error)?;
        if attempt.is_none() {
            return Err(store_error(
                "legacy CAS copy completion lacks its reserved attempt",
            ));
        }
        if let Some(receipt) = prepared_legacy_blob_copy_on(&transaction, backend, digest).await? {
            if receipt.size_bytes != size_bytes {
                return Err(store_error(
                    "legacy CAS copy size disagrees with selected evidence",
                ));
            }
            transaction.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_blob_cutover_copies SET verified_at={}
                 WHERE generation_id={} AND digest={} AND size_bytes={} AND verified_at IS NULL",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.datetime_value(self.infrastructure_now()),
                    backend.uuid_value(generation.id),
                    digest.into(),
                    size.into(),
                ],
            ))
            .await
            .map_err(store_error)?;
        if updated.rows_affected() != 1 {
            return Err(store_error(
                "legacy CAS copy receipt changed under digest fence",
            ));
        }
        let receipt = prepared_legacy_blob_copy_on(&transaction, backend, digest)
            .await?
            .ok_or_else(|| store_error("legacy CAS copy receipt disappeared"))?;
        if receipt.generation_id != generation.id || receipt.size_bytes != size_bytes {
            return Err(store_error(
                "legacy CAS copy receipt does not match completed allocation",
            ));
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }
}
