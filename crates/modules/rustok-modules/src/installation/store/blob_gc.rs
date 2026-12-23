use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::backend::SupportedBackend;

use super::super::blob_gc::{
    ARTIFACT_BLOB_GC_CLAIM_LEASE_SECONDS, ArtifactBlobGcCandidate, ArtifactBlobGcCandidateState,
    ArtifactBlobGcClaimOutcome, ArtifactBlobGcMarkOutcome,
};
use super::super::error::ModuleInstallationError;
use super::super::traits::ArtifactBlobGcCandidateStore;
use super::super::types::StagedArtifactBlob;
use super::SeaOrmArtifactInstallationStore;
use super::blob_generation::{BlobGeneration, active_generation_on};

#[async_trait]
impl ArtifactBlobGcCandidateStore for SeaOrmArtifactInstallationStore {
    async fn mark_unreferenced_blob(
        &self,
        digest: &str,
        first_seen_unreferenced_at: DateTime<Utc>,
        grace_ends_at: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcMarkOutcome, ModuleInstallationError> {
        self.mark_blob_gc_for_generation(digest, None, first_seen_unreferenced_at, grace_ends_at)
            .await
    }

    async fn claim_unreferenced_blob_gc(
        &self,
        digest: &str,
        now: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcClaimOutcome, ModuleInstallationError> {
        self.claim_blob_gc_for_generation(digest, None, now).await
    }

    async fn revoke_marked_blob_gc_candidate(
        &self,
        digest: &str,
    ) -> Result<bool, ModuleInstallationError> {
        validate_blob_gc_digest(digest)?;
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, digest).await?;
        let Some(candidate) = load_blob_gc_candidate(&transaction, backend, digest, true).await?
        else {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(false);
        };
        if candidate_generation_id(&transaction, backend, digest)
            .await?
            .is_some()
            || candidate.state == ArtifactBlobGcCandidateState::Deleting
            || (!referenced_blob_exists(&transaction, backend, digest).await?
                && active_generation_on(&transaction, backend, digest)
                    .await?
                    .is_none())
        {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(false);
        }
        let revoked = delete_marked_blob_gc_candidate(&transaction, backend, &candidate).await?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(revoked)
    }

    async fn blob_gc_candidates(
        &self,
    ) -> Result<Vec<ArtifactBlobGcCandidate>, ModuleInstallationError> {
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        let rows = transaction
            .query_all_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT digest, first_seen_unreferenced_at, grace_ends_at, state, revision, \
                        delete_started_at, \
                        (SELECT last_revision FROM module_artifact_blob_gc_revisions authority \
                         WHERE authority.digest = module_artifact_blob_gc_candidates.digest) \
                        AS authority_revision \
                 FROM module_artifact_blob_gc_candidates WHERE generation_id IS NULL ORDER BY digest ASC"
                    .to_string(),
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let candidates = rows
            .into_iter()
            .map(|row| blob_gc_candidate_from_row(&row, backend))
            .collect::<Result<Vec<_>, _>>()?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(candidates)
    }

    async fn complete_blob_gc(
        &self,
        digest: &str,
        claimed_revision: u64,
    ) -> Result<bool, ModuleInstallationError> {
        self.complete_blob_gc_for_generation(digest, None, claimed_revision)
            .await
    }
}

impl SeaOrmArtifactInstallationStore {
    /// Inventory comes from owner evidence, never a storage listing. Reserved
    /// orphan bytes have no delete authority. Retired entries are retried only
    /// while their exact durable claim is still outstanding.
    pub(crate) async fn generation_gc_targets(
        &self,
    ) -> Result<Vec<(String, BlobGeneration)>, ModuleInstallationError> {
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        let rows = transaction
            .query_all_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT generation.digest, generation.generation_id, generation.storage_key
             FROM module_artifact_blob_generations generation
             WHERE generation.state='published' OR EXISTS (
                 SELECT 1 FROM module_artifact_blob_gc_candidates candidate
                 WHERE candidate.generation_id=generation.generation_id)
             ORDER BY generation.digest, generation.generation_id",
            ))
            .await
            .map_err(gc_store_error)?;
        let targets = rows
            .iter()
            .map(|row| {
                Ok((
                    row.try_get("", "digest").map_err(gc_store_error)?,
                    BlobGeneration {
                        id: backend
                            .uuid_from_row(row, "generation_id")
                            .map_err(gc_store_error)?,
                        storage_key: row.try_get("", "storage_key").map_err(gc_store_error)?,
                    },
                ))
            })
            .collect::<Result<Vec<_>, ModuleInstallationError>>()?;
        transaction.commit().await.map_err(gc_store_error)?;
        Ok(targets)
    }

    pub(crate) async fn mark_blob_gc_for_generation(
        &self,
        digest: &str,
        generation_id: Option<Uuid>,
        first_seen_unreferenced_at: DateTime<Utc>,
        grace_ends_at: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcMarkOutcome, ModuleInstallationError> {
        validate_blob_gc_digest(digest)?;
        if grace_ends_at < first_seen_unreferenced_at {
            return Err(ModuleInstallationError::Store(
                "artifact blob GC grace period cannot end before the first unreferenced observation"
                    .into(),
            ));
        }
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, digest).await?;
        let existing_candidate =
            load_blob_gc_candidate(&transaction, backend, digest, true).await?;
        delete_expired_blob_publication_reservations(
            &transaction,
            backend,
            digest,
            first_seen_unreferenced_at,
        )
        .await?;
        let active = active_generation_on(&transaction, backend, digest).await?;
        if active.as_ref().map(|generation| generation.id) != generation_id
            || referenced_blob_exists(&transaction, backend, digest).await?
            || retained_blob_exists(&transaction, backend, digest).await?
            || live_blob_publication_reservation_exists(
                &transaction,
                backend,
                digest,
                first_seen_unreferenced_at,
            )
            .await?
        {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(ArtifactBlobGcMarkOutcome::Referenced);
        }
        if let Some(candidate) = existing_candidate {
            let binding = candidate_generation_id(&transaction, backend, digest).await?;
            if binding == generation_id {
                transaction.commit().await.map_err(gc_store_error)?;
                return Ok(match candidate.state {
                    ArtifactBlobGcCandidateState::Marked => {
                        ArtifactBlobGcMarkOutcome::AlreadyMarked(candidate)
                    }
                    ArtifactBlobGcCandidateState::Deleting => {
                        ArtifactBlobGcMarkOutcome::AlreadyDeleting(candidate)
                    }
                });
            }
            // A legacy mark cannot supply the grace period for a new physical
            // generation. Discard only the non-destructive intent; never
            // reinterpret a legacy delete claim.
            if generation_id.is_some()
                && binding.is_none()
                && candidate.state == ArtifactBlobGcCandidateState::Marked
            {
                if !delete_marked_blob_gc_candidate(&transaction, backend, &candidate).await? {
                    return Err(gc_store_error("legacy CAS mark changed under digest fence"));
                }
            } else {
                transaction.commit().await.map_err(gc_store_error)?;
                return Ok(ArtifactBlobGcMarkOutcome::Referenced);
            }
        }
        let revision = advance_blob_gc_revision(&transaction, backend, digest).await?;
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_blob_gc_candidates \
                     (digest, first_seen_unreferenced_at, grace_ends_at, state, revision, \
                      delete_started_at, created_at, updated_at, generation_id) \
                     VALUES ({}, {}, {}, 'marked', {}, NULL, {}, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                ),
                vec![
                    digest.into(),
                    backend.datetime_value(first_seen_unreferenced_at),
                    backend.datetime_value(grace_ends_at),
                    revision.into(),
                    backend.datetime_value(first_seen_unreferenced_at),
                    backend.datetime_value(first_seen_unreferenced_at),
                    backend.optional_uuid_value(generation_id),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let candidate = load_blob_gc_candidate(&transaction, backend, digest, false)
            .await?
            .ok_or_else(|| {
                ModuleInstallationError::Store(
                    "artifact blob GC candidate disappeared inside its marking transaction".into(),
                )
            })?;
        if inserted.rows_affected() != 1 {
            return Err(ModuleInstallationError::Store(
                "artifact blob GC candidate insert did not affect exactly one row".into(),
            ));
        }
        let outcome = ArtifactBlobGcMarkOutcome::Marked(candidate);
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(outcome)
    }

    pub(crate) async fn claim_blob_gc_for_generation(
        &self,
        digest: &str,
        generation_id: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcClaimOutcome, ModuleInstallationError> {
        validate_blob_gc_digest(digest)?;
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, digest).await?;
        let Some(candidate) = load_blob_gc_candidate(&transaction, backend, digest, true).await?
        else {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(ArtifactBlobGcClaimOutcome::Missing);
        };

        let binding = candidate_generation_id(&transaction, backend, digest).await?;
        if binding != generation_id {
            transaction.commit().await.map_err(gc_store_error)?;
            return Ok(match candidate.state {
                ArtifactBlobGcCandidateState::Deleting => {
                    ArtifactBlobGcClaimOutcome::ClaimInProgress(candidate)
                }
                ArtifactBlobGcCandidateState::Marked if generation_id.is_some() => {
                    ArtifactBlobGcClaimOutcome::Missing
                }
                ArtifactBlobGcCandidateState::Marked => {
                    ArtifactBlobGcClaimOutcome::Referenced { revoked: false }
                }
            });
        }
        let active = active_generation_on(&transaction, backend, digest).await?;
        if let Some(id) = generation_id {
            let valid = match candidate.state {
                ArtifactBlobGcCandidateState::Marked => {
                    active.as_ref().map(|generation| generation.id) == Some(id)
                }
                ArtifactBlobGcCandidateState::Deleting => {
                    active.is_none()
                        && retired_generation_matches(
                            &transaction,
                            backend,
                            digest,
                            id,
                            candidate.revision,
                        )
                        .await?
                }
            };
            if !valid {
                return Err(gc_store_error(
                    "CAS GC candidate has no matching physical generation authority",
                ));
            }
        }

        delete_expired_blob_publication_reservations(&transaction, backend, digest, now).await?;
        if live_blob_publication_reservation_exists(&transaction, backend, digest, now).await? {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(ArtifactBlobGcClaimOutcome::Referenced { revoked: false });
        }

        if (generation_id.is_none() && active.is_some())
            || referenced_blob_exists(&transaction, backend, digest).await?
            || retained_blob_exists(&transaction, backend, digest).await?
        {
            let revoked = match candidate.state {
                ArtifactBlobGcCandidateState::Marked => {
                    delete_marked_blob_gc_candidate(&transaction, backend, &candidate).await?
                }
                ArtifactBlobGcCandidateState::Deleting => false,
            };
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(ArtifactBlobGcClaimOutcome::Referenced { revoked });
        }

        match candidate.state {
            ArtifactBlobGcCandidateState::Marked if now < candidate.grace_ends_at => {
                transaction
                    .commit()
                    .await
                    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
                return Ok(ArtifactBlobGcClaimOutcome::GraceNotElapsed(candidate));
            }
            ArtifactBlobGcCandidateState::Deleting => {
                if generation_id.is_some() {
                    // Retirement is already committed and the physical key can
                    // never be reused. Duplicate deletes of that exact key are
                    // safe without a timeout, lease takeover, or new revision.
                    transaction.commit().await.map_err(gc_store_error)?;
                    return Ok(ArtifactBlobGcClaimOutcome::Claimed(candidate));
                }
                let delete_started_at = candidate.delete_started_at.ok_or_else(|| {
                    ModuleInstallationError::Store(
                        "deleting artifact blob GC candidate has no claim start timestamp".into(),
                    )
                })?;
                let stale_at = delete_started_at
                    .checked_add_signed(chrono::Duration::seconds(
                        ARTIFACT_BLOB_GC_CLAIM_LEASE_SECONDS,
                    ))
                    .ok_or_else(|| {
                        ModuleInstallationError::Store(
                            "artifact blob GC claim lease exceeds the supported timestamp range"
                                .into(),
                        )
                    })?;
                // The storage delete is unconditional by digest. A lease
                // timeout cannot revoke an already issued external effect.
                // Keep the durable claim until its original completion or
                // offline reconciliation after all old workers are drained.
                if now >= stale_at {
                    tracing::warn!(
                        %digest, revision = candidate.revision,
                        "Stalled CAS GC claim requires storage reconciliation; automatic reclaim is unsafe"
                    );
                }
                transaction
                    .commit()
                    .await
                    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
                return Ok(ArtifactBlobGcClaimOutcome::ClaimInProgress(candidate));
            }
            ArtifactBlobGcCandidateState::Marked => {}
        }

        let claimed_revision_value =
            advance_blob_gc_revision(&transaction, backend, digest).await?;
        let claimed_revision = u64::try_from(claimed_revision_value).map_err(|_| {
            ModuleInstallationError::Store("artifact blob GC candidate revision overflow".into())
        })?;
        if claimed_revision <= candidate.revision {
            return Err(ModuleInstallationError::Store(
                "artifact blob GC revision authority is behind its candidate".into(),
            ));
        }
        let expected_revision_value = i64::try_from(candidate.revision).map_err(|_| {
            ModuleInstallationError::Store("artifact blob GC candidate revision overflow".into())
        })?;
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_blob_gc_candidates \
                     SET state = 'deleting', revision = {}, delete_started_at = {}, updated_at = {} \
                     WHERE digest = {} AND state = {} AND revision = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                ),
                vec![
                    claimed_revision_value.into(),
                    backend.datetime_value(now),
                    backend.datetime_value(now),
                    digest.into(),
                    candidate.state.as_str().into(),
                    expected_revision_value.into(),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if updated.rows_affected() != 1 {
            return Err(ModuleInstallationError::Store(
                "artifact blob GC candidate changed while its collection claim was recorded".into(),
            ));
        }
        if let Some(id) = generation_id {
            let retired = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "UPDATE module_artifact_blob_generations
                     SET state='retired', retired_claim_revision={}
                     WHERE generation_id={} AND digest={} AND state='published'",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                    ),
                    vec![
                        claimed_revision_value.into(),
                        backend.uuid_value(id),
                        digest.into(),
                    ],
                ))
                .await
                .map_err(gc_store_error)?;
            if retired.rows_affected() != 1 {
                return Err(gc_store_error(
                    "CAS physical retirement did not affect exactly one generation",
                ));
            }
        }
        let claimed = ArtifactBlobGcCandidate {
            state: ArtifactBlobGcCandidateState::Deleting,
            revision: claimed_revision,
            delete_started_at: Some(now),
            ..candidate
        };
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(ArtifactBlobGcClaimOutcome::Claimed(claimed))
    }

    pub(crate) async fn complete_blob_gc_for_generation(
        &self,
        digest: &str,
        generation_id: Option<Uuid>,
        claimed_revision: u64,
    ) -> Result<bool, ModuleInstallationError> {
        validate_blob_gc_digest(digest)?;
        if claimed_revision == 0 {
            return Err(ModuleInstallationError::Store(
                "artifact blob GC completion requires a positive claimed revision".into(),
            ));
        }
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, digest).await?;
        let Some(candidate) = load_blob_gc_candidate(&transaction, backend, digest, true).await?
        else {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(false);
        };
        if candidate.state != ArtifactBlobGcCandidateState::Deleting
            || candidate.revision != claimed_revision
            || candidate_generation_id(&transaction, backend, digest).await? != generation_id
        {
            transaction.commit().await.map_err(gc_store_error)?;
            return Ok(false);
        }
        if let Some(id) = generation_id
            && !retired_generation_matches(&transaction, backend, digest, id, claimed_revision)
                .await?
        {
            return Err(gc_store_error(
                "CAS completion lacks exact retired generation authority",
            ));
        }
        if active_generation_on(&transaction, backend, digest)
            .await?
            .is_some()
            || referenced_blob_exists(&transaction, backend, digest).await?
            || retained_blob_exists(&transaction, backend, digest).await?
            || blob_publication_reservation_exists(&transaction, backend, digest).await?
        {
            if generation_id.is_some() {
                return Err(gc_store_error(
                    "CAS generation completion conflicts with a live reference or reservation",
                ));
            }
            transaction.commit().await.map_err(gc_store_error)?;
            return Ok(false);
        }
        let claimed_revision_value = i64::try_from(claimed_revision).map_err(|_| {
            ModuleInstallationError::Store("artifact blob GC candidate revision overflow".into())
        })?;
        let deleted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "DELETE FROM module_artifact_blob_gc_candidates \
                     WHERE digest = {} AND state = 'deleting' AND revision = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![digest.into(), claimed_revision_value.into()],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let completed = deleted.rows_affected() == 1;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(completed)
    }
}

fn gc_store_error(error: impl std::fmt::Display) -> ModuleInstallationError {
    ModuleInstallationError::Store(error.to_string())
}

async fn candidate_generation_id<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<Option<Uuid>, ModuleInstallationError> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT generation_id FROM module_artifact_blob_gc_candidates WHERE digest={}",
                backend.placeholder(1)
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(gc_store_error)?
        .ok_or_else(|| gc_store_error("CAS GC candidate disappeared under digest fence"))?;
    backend
        .optional_uuid_from_row(&row, "generation_id")
        .map_err(gc_store_error)
}

async fn retired_generation_matches<C: ConnectionTrait>(
    db: &C,
    backend: SupportedBackend,
    digest: &str,
    id: Uuid,
    revision: u64,
) -> Result<bool, ModuleInstallationError> {
    let revision = i64::try_from(revision).map_err(gc_store_error)?;
    Ok(db.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT 1 FROM module_artifact_blob_generations
             WHERE digest={} AND generation_id={} AND state='retired' AND retired_claim_revision={}",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
        ),
        vec![digest.into(), backend.uuid_value(id), revision.into()],
    )).await.map_err(gc_store_error)?.is_some())
}

/// Permanent per-digest authority also fences the absent-candidate case.
/// Acquire before reading candidate or inserting a publication reservation.
pub(super) async fn lock_blob_gc_revision<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<(), ModuleInstallationError> {
    // Exclude existing keys before INSERT: SQLite's permanent-identity
    // guard also rejects INSERT OR REPLACE of a previously allocated digest.
    connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_blob_gc_revisions (digest, last_revision)
                 SELECT {}, 0 WHERE NOT EXISTS (
                     SELECT 1 FROM module_artifact_blob_gc_revisions WHERE digest = {})
                 ON CONFLICT (digest) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![digest.into(), digest.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let locked = connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_blob_gc_revisions SET last_revision = last_revision
                 WHERE digest = {}",
                backend.placeholder(1),
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if locked.rows_affected() != 1 {
        return Err(ModuleInstallationError::Store(
            "artifact blob GC revision authority could not be locked".into(),
        ));
    }
    Ok(())
}

async fn advance_blob_gc_revision<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<i64, ModuleInstallationError> {
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_blob_gc_revisions SET last_revision = last_revision + 1 \
                 WHERE digest = {} AND last_revision < 9223372036854775807 \
                 RETURNING last_revision",
                backend.placeholder(1),
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::Store("artifact blob GC revision exhausted or absent".into())
        })?;
    row.try_get("", "last_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))
}

fn validate_blob_gc_digest(digest: &str) -> Result<(), ModuleInstallationError> {
    if digest.is_empty() || digest.trim() != digest {
        return Err(ModuleInstallationError::Store(
            "artifact blob GC requires a non-empty canonical digest".into(),
        ));
    }
    Ok(())
}

/// Persisted holds (including elapsed holds awaiting reaping) prevent a
/// physical claim. The database claim trigger repeats this check under the
/// same admission gate as hold insertion; this read alone is not a fence.
async fn retained_blob_exists<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<bool, ModuleInstallationError> {
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 AS present FROM module_retention_cas_digest_refs WHERE digest = {} LIMIT 1",
                backend.placeholder(1),
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(row.is_some())
}

async fn referenced_blob_exists(
    connection: &DatabaseTransaction,
    backend: SupportedBackend,
    digest: &str,
) -> Result<bool, ModuleInstallationError> {
    super::require_complete_admission_visibility(connection, backend).await?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 AS present FROM module_artifact_admissions admission \
                 WHERE admission.payload_digest = {} \
                   AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                                   WHERE uninstall.installation_id = admission.installation_id) \
                 LIMIT 1",
                backend.placeholder(1),
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(row.is_some())
}

pub(super) fn validate_blob_publication_reservation(
    staged: &StagedArtifactBlob,
) -> Result<(), ModuleInstallationError> {
    validate_blob_gc_digest(&staged.digest)?;
    if staged.stage_id.is_nil() {
        return Err(ModuleInstallationError::Store(
            "artifact blob publication reservation requires a non-nil stage identity".into(),
        ));
    }
    Ok(())
}

pub(super) async fn delete_expired_blob_publication_reservations<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
    now: DateTime<Utc>,
) -> Result<(), ModuleInstallationError> {
    // Do not let a background mark or failed admission erase persisted
    // drain blockers merely because their time lease has elapsed. Serialize
    // reaping with drain start, just like new reservation admission. Exact
    // owner release/consumption remains a separate settlement operation.
    let lock = match backend {
        SupportedBackend::Postgres => " FOR SHARE NOWAIT",
        SupportedBackend::Sqlite => "",
    };
    let row = connection
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!(
                "SELECT phase FROM module_artifact_storage_cutover
                 WHERE state_id='current'{lock}"
            ),
        ))
        .await
        .map_err(gc_store_error)?
        .ok_or_else(|| gc_store_error("CAS cutover authority is missing"))?;
    let phase: String = row.try_get("", "phase").map_err(gc_store_error)?;
    match phase.as_str() {
        "legacy" => {}
        "draining" | "database_drained" => return Ok(()),
        _ => return Err(gc_store_error("unknown CAS cutover phase")),
    }
    connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "DELETE FROM module_artifact_blob_publication_reservations \
                 WHERE digest = {} AND expires_at <= {}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![digest.into(), backend.datetime_value(now)],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(())
}

async fn live_blob_publication_reservation_exists<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
    now: DateTime<Utc>,
) -> Result<bool, ModuleInstallationError> {
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 AS present FROM module_artifact_blob_publication_reservations \
                 WHERE digest = {} AND expires_at > {} LIMIT 1",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![digest.into(), backend.datetime_value(now)],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(row.is_some())
}

async fn blob_publication_reservation_exists<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<bool, ModuleInstallationError> {
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 AS present FROM module_artifact_blob_publication_reservations \
                 WHERE digest = {} LIMIT 1",
                backend.placeholder(1),
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(row.is_some())
}

async fn consume_blob_publication_reservation_for_admission<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    staged: &StagedArtifactBlob,
    committed_at: DateTime<Utc>,
) -> Result<(), ModuleInstallationError> {
    validate_blob_publication_reservation(staged)?;
    let deleted = connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "DELETE FROM module_artifact_blob_publication_reservations \
                 WHERE stage_id = {} AND digest = {} AND expires_at > {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(staged.stage_id),
                staged.digest.clone().into(),
                backend.datetime_value(committed_at),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if deleted.rows_affected() != 1 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "artifact blob publication reservation is missing or expired; retry admission so its bytes are republished"
                .into(),
        ));
    }
    Ok(())
}

pub(super) async fn load_blob_gc_candidate<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
    for_update: bool,
) -> Result<Option<ArtifactBlobGcCandidate>, ModuleInstallationError> {
    let lock_clause = match (backend, for_update) {
        (SupportedBackend::Postgres, true) => " FOR UPDATE",
        _ => "",
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT digest, first_seen_unreferenced_at, grace_ends_at, state, revision, \
                        delete_started_at, \
                        (SELECT last_revision FROM module_artifact_blob_gc_revisions authority \
                         WHERE authority.digest = module_artifact_blob_gc_candidates.digest) \
                        AS authority_revision \
                 FROM module_artifact_blob_gc_candidates WHERE digest = {}{}",
                backend.placeholder(1),
                lock_clause,
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    row.as_ref()
        .map(|row| blob_gc_candidate_from_row(row, backend))
        .transpose()
}

fn blob_gc_candidate_from_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<ArtifactBlobGcCandidate, ModuleInstallationError> {
    let revision: i64 = row
        .try_get("", "revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let authority_revision: Option<i64> = row
        .try_get("", "authority_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if authority_revision != Some(revision) {
        return Err(ModuleInstallationError::Store(
            "artifact blob GC candidate disagrees with durable revision authority".into(),
        ));
    }
    let revision = u64::try_from(revision).map_err(|_| {
        ModuleInstallationError::Store(
            "artifact blob GC candidate revision is outside the supported range".into(),
        )
    })?;
    if revision == 0 {
        return Err(ModuleInstallationError::Store(
            "artifact blob GC candidate revision must be positive".into(),
        ));
    }
    let state: String = row
        .try_get("", "state")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(ArtifactBlobGcCandidate {
        digest: row
            .try_get("", "digest")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        first_seen_unreferenced_at: backend
            .datetime_from_row(row, "first_seen_unreferenced_at")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        grace_ends_at: backend
            .datetime_from_row(row, "grace_ends_at")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        state: ArtifactBlobGcCandidateState::from_stored(&state)?,
        revision,
        delete_started_at: backend
            .optional_datetime_from_row(row, "delete_started_at")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
    })
}

async fn delete_marked_blob_gc_candidate<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    candidate: &ArtifactBlobGcCandidate,
) -> Result<bool, ModuleInstallationError> {
    if candidate.state != ArtifactBlobGcCandidateState::Marked {
        return Ok(false);
    }
    let revision = i64::try_from(candidate.revision).map_err(|_| {
        ModuleInstallationError::Store("artifact blob GC candidate revision overflow".into())
    })?;
    let deleted = connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "DELETE FROM module_artifact_blob_gc_candidates \
                 WHERE digest = {} AND state = 'marked' AND revision = {}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![candidate.digest.clone().into(), revision.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if deleted.rows_affected() > 1 {
        return Err(ModuleInstallationError::Store(
            "artifact blob GC candidate revocation affected multiple rows".into(),
        ));
    }
    Ok(deleted.rows_affected() == 1)
}

pub(super) async fn fence_blob_gc_candidate_for_admission<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    staged: &StagedArtifactBlob,
    committed_at: DateTime<Utc>,
) -> Result<(), ModuleInstallationError> {
    lock_blob_gc_revision(connection, backend, &staged.digest).await?;
    let candidate = load_blob_gc_candidate(connection, backend, &staged.digest, true).await?;
    // The exact reservation proves that no GC claim could be authorized
    // between this attempt's CAS publish and this commit transaction. It is
    // consumed here so the committed admission reference replaces the
    // pending reference atomically.
    consume_blob_publication_reservation_for_admission(connection, backend, staged, committed_at)
        .await?;
    let Some(candidate) = candidate else {
        return Ok(());
    };
    match candidate.state {
        ArtifactBlobGcCandidateState::Marked => {
            if delete_marked_blob_gc_candidate(connection, backend, &candidate).await? {
                Ok(())
            } else {
                Err(ModuleInstallationError::AdmissionRevisionConflict(
                    "artifact blob GC candidate changed while the admission reference was fenced"
                        .into(),
                ))
            }
        }
        ArtifactBlobGcCandidateState::Deleting => {
            Err(ModuleInstallationError::AdmissionRevisionConflict(
                "artifact blob collection is in progress; retry admission after collection so its bytes are republished"
                    .into(),
            ))
        }
    }
}
