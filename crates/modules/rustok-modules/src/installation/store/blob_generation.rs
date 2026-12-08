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
    let row = db.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT reserved_at, expires_at FROM module_artifact_blob_publication_reservations
             WHERE stage_id={} AND digest={} AND reserved_at<={} AND expires_at>{}",
            backend.placeholder(1), backend.placeholder(2),
            backend.placeholder(3), backend.placeholder(4),
        ),
        vec![
            backend.uuid_value(staged.stage_id), staged.digest.clone().into(),
            backend.datetime_value(now), backend.datetime_value(now),
        ],
    )).await.map_err(store_error)?.ok_or_else(conflict)?;
    Ok((
        backend.datetime_from_row(&row, "reserved_at").map_err(store_error)?,
        backend.datetime_from_row(&row, "expires_at").map_err(store_error)?,
    ))
}

pub(super) async fn active_generation_on<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<Option<BlobGeneration>, ModuleInstallationError> {
    let row = db.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT generation_id, storage_key FROM module_artifact_blob_generations
             WHERE digest={} AND state='published'",
            backend.placeholder(1),
        ),
        vec![digest.into()],
    )).await.map_err(store_error)?;
    row.map(|row| {
        Ok(BlobGeneration {
            id: backend.uuid_from_row(&row, "generation_id").map_err(store_error)?,
            storage_key: row.try_get("", "storage_key").map_err(store_error)?,
        })
    }).transpose()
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
        if staged.stage_id.is_nil() || !crate::installation::valid_digest(&staged.digest)
            || storage_key != format!("module-artifact/objects/platform/generations/{}", staged.stage_id)
        {
            return Err(conflict());
        }
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, &staged.digest).await?;
        require_no_delete_claim(&transaction, backend, &staged.digest).await?;
        let lease = live_lease(&transaction, backend, staged, self.infrastructure_now()).await?;
        let (generation, allocated) =
            if let Some(active) = active_generation_on(&transaction, backend, &staged.digest).await? {
                (active, false)
            } else {
                // A stage is a one-shot allocation identity, not a reusable
                // write lease. Even an ambiguous INSERT or PUT never permits
                // another create at that physical key.
                let generation = BlobGeneration {
                    id: staged.stage_id,
                    storage_key: storage_key.to_owned(),
                };
                let inserted = transaction.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO module_artifact_blob_generations
                         (generation_id,digest,storage_key,state) VALUES ({},{},{},'reserved')",
                        backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                    ),
                    vec![
                        backend.uuid_value(generation.id), staged.digest.clone().into(),
                        generation.storage_key.clone().into(),
                    ],
                )).await.map_err(store_error)?;
                if inserted.rows_affected()!=1 {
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
        if live_lease(&transaction, backend, staged, self.infrastructure_now()).await? != reservation.lease {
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
            let updated = transaction.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_blob_generations SET state='published'
                     WHERE generation_id={} AND digest={} AND storage_key={} AND state='reserved'",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
                ),
                vec![
                    backend.uuid_value(staged.stage_id), staged.digest.clone().into(),
                    reservation.generation.storage_key.clone().into(),
                ],
            )).await.map_err(store_error)?;
            if updated.rows_affected()!=1 {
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
