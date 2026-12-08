use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, Statement};

use crate::backend::SupportedBackend;

use super::super::blob_gc::{
    ARTIFACT_BLOB_GC_CLAIM_LEASE_SECONDS, ArtifactBlobGcCandidate, ArtifactBlobGcCandidateState,
    ArtifactBlobGcClaimOutcome, ArtifactBlobGcMarkOutcome,
};
use super::super::error::ModuleInstallationError;
use super::super::traits::ArtifactBlobGcCandidateStore;
use super::super::types::StagedArtifactBlob;
use super::SeaOrmArtifactInstallationStore;
use super::blob_generation::active_generation_on;

#[async_trait]
impl ArtifactBlobGcCandidateStore for SeaOrmArtifactInstallationStore {
    async fn mark_unreferenced_blob(
        &self,
        digest: &str,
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
        let existing_candidate = load_blob_gc_candidate(&transaction, backend, digest, true).await?;
        delete_expired_blob_publication_reservations(
            &transaction,
            backend,
            digest,
            first_seen_unreferenced_at,
        )
        .await?;
        if active_generation_on(&transaction, backend, digest).await?.is_some()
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
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(match candidate.state {
                ArtifactBlobGcCandidateState::Marked => ArtifactBlobGcMarkOutcome::AlreadyMarked(candidate),
                ArtifactBlobGcCandidateState::Deleting => ArtifactBlobGcMarkOutcome::AlreadyDeleting(candidate),
            });
        }
        let revision = advance_blob_gc_revision(&transaction, backend, digest).await?;
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_blob_gc_candidates \
                     (digest, first_seen_unreferenced_at, grace_ends_at, state, revision, \
                      delete_started_at, created_at, updated_at) \
                     VALUES ({}, {}, {}, 'marked', {}, NULL, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                ),
                vec![
                    digest.into(),
                    backend.datetime_value(first_seen_unreferenced_at),
                    backend.datetime_value(grace_ends_at),
                    revision.into(),
                    backend.datetime_value(first_seen_unreferenced_at),
                    backend.datetime_value(first_seen_unreferenced_at),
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

    async fn claim_unreferenced_blob_gc(
        &self,
        digest: &str,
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

        delete_expired_blob_publication_reservations(&transaction, backend, digest, now).await?;
        if live_blob_publication_reservation_exists(&transaction, backend, digest, now).await? {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(ArtifactBlobGcClaimOutcome::Referenced { revoked: false });
        }

        if active_generation_on(&transaction, backend, digest).await?.is_some()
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

        let claimed_revision_value = advance_blob_gc_revision(&transaction, backend, digest).await?;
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
        if candidate.state == ArtifactBlobGcCandidateState::Deleting
            || (!referenced_blob_exists(&transaction, backend, digest).await?
                && active_generation_on(&transaction, backend, digest).await?.is_none())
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
                 FROM module_artifact_blob_gc_candidates ORDER BY digest ASC"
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
            || active_generation_on(&transaction, backend, digest).await?.is_some()
            || referenced_blob_exists(&transaction, backend, digest).await?
            || retained_blob_exists(&transaction, backend, digest).await?
            || blob_publication_reservation_exists(&transaction, backend, digest).await?
        {
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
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
        .ok_or_else(|| ModuleInstallationError::Store("artifact blob GC revision exhausted or absent".into()))?;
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

async fn referenced_blob_exists<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    digest: &str,
) -> Result<bool, ModuleInstallationError> {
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
