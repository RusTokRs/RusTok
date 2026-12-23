//! Garbage collection service for expired artifact data objects.

use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::constants::*;
use super::error::*;
use super::helpers::*;
use super::objects_persistence::*;
use super::types::*;
use super::*;

/// Worker-local position in one finite round of a tenant's candidate queue.
/// This is only scheduling state; dropping it restarts the scan, not deletion.
#[derive(Default)]
pub struct ArtifactDataObjectGcCursor {
    round: Option<ArtifactDataObjectGcRound>,
}

impl ArtifactDataObjectGcCursor {
    /// Whether this cursor is ready to start a fresh round.
    pub fn is_idle(&self) -> bool {
        self.round.is_none()
    }
}

struct ArtifactDataObjectGcRound {
    tenant_id: Uuid,
    through: CandidateOrderKey,
    after: Option<CandidateOrderKey>,
}

// Preserve the database's exact ordering values. In particular, re-encoding
// a parsed SQLite timestamp can move the page boundary for equal timestamps.
struct CandidateOrderKey {
    queued_at: SqlValue,
    candidate_id: SqlValue,
}

impl CandidateOrderKey {
    fn from_row(row: &QueryResult, backend: SupportedBackend) -> Result<Self, ArtifactDataError> {
        let (queued_at, candidate_id) = match backend {
            SupportedBackend::Postgres => (
                backend.datetime_value(
                    backend
                        .datetime_from_row(row, "queued_at")
                        .map_err(storage_error)?,
                ),
                backend.uuid_value(uuid_from_row(row, "candidate_id", backend)?),
            ),
            SupportedBackend::Sqlite => (
                row.try_get::<String>("", "queued_at")
                    .map_err(storage_error)?
                    .into(),
                match row.try_get::<String>("", "candidate_id") {
                    Ok(id) => id.into(),
                    Err(_) => row
                        .try_get::<Vec<u8>>("", "candidate_id")
                        .map_err(storage_error)?
                        .into(),
                },
            ),
        };
        Ok(Self {
            queued_at,
            candidate_id,
        })
    }
}

/// Deletes only unreferenced object bytes explicitly queued by the owner
/// in namespaces without persisted holds. The durable claim fences hold
/// admission in the database; a scheduling read alone cannot authorize
/// deletion. Candidate discovery and completion remain tenant-scoped.
///
/// Each deletion uses the durable order required for external effects:
///
/// 1. claim the candidate and commit that intent;
/// 2. delete the object bytes with no database transaction or namespace lock
///    held;
/// 3. delete exactly the claimed candidate revision in a completion
///    transaction.
///
/// A crash between those steps leaves a `deleting` candidate. Lease-based
/// recovery and the initial claim both require permanent publication
/// evidence for a never-reused physical key. Old keys with surviving
/// metadata were backfilled; absence of evidence requires offline recovery.
#[derive(Clone)]
pub struct SeaOrmArtifactDataObjectGcService {
    db: DatabaseConnection,
    storage: StorageRuntime,
}

impl SeaOrmArtifactDataObjectGcService {
    pub fn new(db: DatabaseConnection, storage: StorageRuntime) -> Self {
        Self { db, storage }
    }

    /// Examine one bounded page in queue order. Retained rows and failures
    /// after a row has been read do not pin the head of the queue. A round
    /// ends at the tail observed when it starts, even if writes continue.
    /// The cursor grants no deletion authority and must not be shared across tenants.
    pub async fn sweep_tenant(
        &self,
        tenant_id: Uuid,
        limit: u32,
        cursor: &mut ArtifactDataObjectGcCursor,
    ) -> Result<ArtifactDataObjectGcResult, ArtifactDataError> {
        if tenant_id.is_nil()
            || limit == 0
            || limit > MAX_ARTIFACT_OBJECT_GC_BATCH_SIZE
            || cursor
                .round
                .as_ref()
                .is_some_and(|round| round.tenant_id != tenant_id)
        {
            return Err(ArtifactDataError::InvalidObject);
        }
        let transaction = self.db.begin().await.map_err(storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let checked_at = gc_database_clock(&transaction, backend).await?;
        let p = |index| backend.placeholder(index);
        let new_round = if cursor.round.is_none() {
            let tail = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT queued_at, candidate_id
                         FROM module_artifact_data_object_gc_candidates
                         WHERE tenant_id = {}
                         ORDER BY queued_at DESC, candidate_id DESC LIMIT 1",
                        p(1),
                    ),
                    [backend.uuid_value(tenant_id)],
                ))
                .await
                .map_err(storage_error)?;
            let Some(tail) = tail else {
                transaction.commit().await.map_err(storage_error)?;
                return Ok(ArtifactDataObjectGcResult::default());
            };
            Some(ArtifactDataObjectGcRound {
                tenant_id,
                through: CandidateOrderKey::from_row(&tail, backend)?,
                after: None,
            })
        } else {
            None
        };
        let mut values = vec![backend.uuid_value(tenant_id)];
        let round = cursor
            .round
            .as_ref()
            .or(new_round.as_ref())
            .ok_or(ArtifactDataError::InvalidObject)?;
        let after_clause = match &round.after {
            Some(after) => {
                values.push(after.queued_at.clone());
                values.push(after.candidate_id.clone());
                format!(
                    "AND (candidate.queued_at, candidate.candidate_id) > ({}, {})",
                    p(2),
                    p(3)
                )
            }
            None => String::new(),
        };
        let tail = &round.through;
        values.push(tail.queued_at.clone());
        let tail_time = p(values.len());
        values.push(tail.candidate_id.clone());
        let tail_id = p(values.len());
        values.push((i64::from(limit) + 1).into());
        let page_limit = p(values.len());
        // Use the namespace index and the same persisted-hold predicate as the
        // delete-claim triggers. Elapsed holds still protect until reaped.
        // This is a scheduling hint only; the claim rechecks under its fence.
        let hold_predicate = match backend {
            SupportedBackend::Postgres => {
                "target->>'target_type' = 'ArtifactDataObject'
                 AND target #>> '{identity,namespace_instance_id}' = candidate.namespace_instance_id::text"
            }
            SupportedBackend::Sqlite => {
                "json_extract(target, '$.target_type') = 'ArtifactDataObject'
                 AND replace(lower(json_extract(target, '$.identity.namespace_instance_id')), '-', '') =
                     CASE WHEN typeof(candidate.namespace_instance_id) = 'blob'
                          THEN lower(hex(candidate.namespace_instance_id))
                          ELSE replace(lower(candidate.namespace_instance_id), '-', '') END"
            }
        };
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT candidate.candidate_id, candidate.tenant_id, candidate.data_owner_id,
                            candidate.namespace_instance_id, candidate.policy_revision, candidate.storage_key,
                            candidate.queued_at, namespace.module_slug, namespace.data_contract_revision,
                            namespace.data_contract_digest,
                            EXISTS (SELECT 1 FROM module_retention_holds
                                    WHERE {hold_predicate}) AS namespace_held
                     FROM module_artifact_data_object_gc_candidates candidate
                     JOIN module_artifact_data_namespaces namespace
                       ON namespace.tenant_id = candidate.tenant_id AND namespace.data_owner_id = candidate.data_owner_id
                      AND namespace.namespace_instance_id = candidate.namespace_instance_id
                     WHERE candidate.tenant_id = {} {after_clause}
                       AND (candidate.queued_at, candidate.candidate_id) <= ({tail_time}, {tail_id})
                     ORDER BY candidate.queued_at, candidate.candidate_id LIMIT {page_limit}",
                    p(1),
                ),
                values,
            ))
            .await
            .map_err(storage_error)?;
        transaction.commit().await.map_err(storage_error)?;

        let has_more = rows.len() > limit as usize;
        let mut result = ArtifactDataObjectGcResult::default();
        if let Some(new_round) = new_round {
            cursor.round = Some(new_round);
        }
        let round = cursor
            .round
            .as_mut()
            .ok_or(ArtifactDataError::InvalidObject)?;
        for row in rows.into_iter().take(limit as usize) {
            round.after = Some(CandidateOrderKey::from_row(&row, backend)?);

            let queued_at = backend
                .datetime_from_row(&row, "queued_at")
                .map_err(storage_error)?;
            let namespace_held = backend
                .bool_from_row(&row, "namespace_held")
                .map_err(storage_error)?;
            let candidate = artifact_data_object_gc_candidate_from_row(row, backend)?;
            let grace_elapsed = queued_at
                .checked_add_signed(Duration::seconds(
                    ARTIFACT_DATA_OBJECT_GC_RETENTION_WINDOW_SECONDS,
                ))
                .is_some_and(|delete_after| delete_after <= checked_at);
            if !grace_elapsed || namespace_held {
                result.retained = result
                    .retained
                    .checked_add(1)
                    .ok_or(ArtifactDataError::Storage("GC result overflow".to_string()))?;
                continue;
            }

            let Some(claimed_revision) = self.claim_candidate(tenant_id, &candidate).await? else {
                result.retained = result
                    .retained
                    .checked_add(1)
                    .ok_or(ArtifactDataError::Storage("GC result overflow".to_string()))?;
                continue;
            };

            // The claim transaction has committed and released the namespace
            // lock. Only now may the sweep cross the external storage
            // boundary; uncertainty leaves the durable claim for lease-based
            // retry instead of rolling back an already-deleted object.
            let path = Path::from(candidate.storage_key.as_str());
            match self.storage.objects.delete(&path).await {
                Ok(()) => {}
                // Every committed claim has retired exact, never-reused
                // publication evidence, so NotFound is a safe retry outcome.
                Err(object_store::Error::NotFound { .. }) => {}
                Err(error) => return Err(storage_error(error)),
            }
            crate::collection_absence::confirm_absence(&self.storage, &path)
                .await
                .map_err(storage_error)?;

            self.complete_candidate(tenant_id, &candidate, claimed_revision)
                .await?;
            result.deleted = result
                .deleted
                .checked_add(1)
                .ok_or(ArtifactDataError::Storage("GC result overflow".to_string()))?;
        }
        if !has_more {
            cursor.round = None;
        }
        Ok(result)
    }

    /// Lists a bounded keyset page of tenants with queued object-GC candidates.
    ///
    /// The global inventory scan runs under the transaction-local platform
    /// owner scope and returns only tenant IDs; candidate reads and deletion
    /// remain inside each tenant-scoped sweep. Results are unique and ordered
    /// by UUID. When `after` is present, only IDs strictly greater than that
    /// cursor are returned. The caller should retain the last ID from a full
    /// page and wrap to `None` after a short or empty page. This is a live
    /// inventory, not a snapshot: candidates inserted behind the cursor are
    /// discovered after the next wrap.
    pub async fn tenants_with_candidates_after(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<Uuid>, ArtifactDataError> {
        if limit == 0
            || limit > MAX_ARTIFACT_OBJECT_GC_TENANT_SCAN
            || after.is_some_and(|cursor| cursor.is_nil())
        {
            return Err(ArtifactDataError::InvalidObject);
        }
        // The candidates table is tenant-RLS-scoped on PostgreSQL; the
        // inventory scan runs under the transaction-local platform owner
        // scope (policy bypass) and returns tenant identifiers only.
        let transaction = self.db.begin().await.map_err(storage_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let mut values = Vec::with_capacity(2);
        let after_clause = if let Some(cursor) = after {
            values.push(backend.uuid_value(cursor));
            format!("WHERE tenant_id > {}", backend.placeholder(values.len()))
        } else {
            String::new()
        };
        values.push(i64::from(limit).into());
        let limit_placeholder = backend.placeholder(values.len());
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT DISTINCT tenant_id FROM module_artifact_data_object_gc_candidates \
                     {after_clause} ORDER BY tenant_id LIMIT {limit_placeholder}"
                ),
                values,
            ))
            .await
            .map_err(storage_error)?;
        let mut tenant_ids = Vec::with_capacity(rows.len());
        for row in rows {
            let tenant_id = uuid_from_row(&row, "tenant_id", backend)?;
            if tenant_id.is_nil() {
                return Err(ArtifactDataError::Storage(
                    "artifact data object GC candidate carries the nil tenant id".to_string(),
                ));
            }
            tenant_ids.push(tenant_id);
        }
        transaction.commit().await.map_err(storage_error)?;
        Ok(tenant_ids)
    }

    async fn claim_candidate(
        &self,
        tenant_id: Uuid,
        candidate: &ArtifactDataObjectGcCandidate,
    ) -> Result<Option<u64>, ArtifactDataError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;

        let namespace = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT namespace_revision FROM module_artifact_data_namespaces
                     WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}{}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    namespace_lock_clause(backend),
                ),
                namespace_values(&candidate.scope, backend)?,
            ))
            .await
            .map_err(storage_error)?;
        if namespace.is_none() {
            transaction.commit().await.map_err(storage_error)?;
            return Ok(None);
        }

        let Some(candidate_row) = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT state, revision, queued_at, delete_started_at
                     FROM module_artifact_data_object_gc_candidates
                     WHERE tenant_id = {} AND candidate_id = {} AND storage_key = {}
                       AND data_owner_id = {} AND namespace_instance_id = {} AND policy_revision = {}{}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    namespace_lock_clause(backend),
                ),
                vec![
                    backend.uuid_value(tenant_id),
                    backend.uuid_value(candidate.candidate_id),
                    candidate.storage_key.clone().into(),
                    backend.uuid_value(candidate.scope.data_owner_id),
                    backend.uuid_value(candidate.scope.namespace_instance_id),
                    revision_value(candidate.scope.policy_revision)?,
                ],
            ))
            .await
            .map_err(storage_error)?
        else {
            transaction.commit().await.map_err(storage_error)?;
            return Ok(None);
        };

        // The inventory is not collection authority. Re-read grace and the
        // live database clock after both owner locks have been acquired.
        let claimed_at = gc_database_clock(&transaction, backend).await?;
        let queued_at = backend
            .datetime_from_row(&candidate_row, "queued_at")
            .map_err(storage_error)?;
        if queued_at
            .checked_add_signed(Duration::seconds(
                ARTIFACT_DATA_OBJECT_GC_RETENTION_WINDOW_SECONDS,
            ))
            .is_none_or(|deadline| deadline > claimed_at)
        {
            transaction.commit().await.map_err(storage_error)?;
            return Ok(None);
        }
        let state: String = candidate_row.try_get("", "state").map_err(storage_error)?;
        let revision: i64 = candidate_row
            .try_get("", "revision")
            .map_err(storage_error)?;
        let revision = u64::try_from(revision).map_err(|_| {
            ArtifactDataError::Storage(
                "artifact data object GC candidate revision is outside the supported range"
                    .to_string(),
            )
        })?;
        if revision == 0 {
            return Err(ArtifactDataError::Storage(
                "artifact data object GC candidate revision must be positive".to_string(),
            ));
        }
        let delete_started_at = backend
            .optional_datetime_from_row(&candidate_row, "delete_started_at")
            .map_err(storage_error)?;

        let key_state = private_object_key_state(
            &transaction,
            tenant_id,
            candidate.scope.data_owner_id,
            candidate.scope.namespace_instance_id,
            &candidate.storage_key,
        )
        .await?;
        let key_retired = match key_state.as_ref() {
            Some((state, retired)) if state == "published" => *retired,
            Some((state, _)) if state == "reserved" => {
                transaction.commit().await.map_err(storage_error)?;
                return Ok(None);
            }
            None => {
                // Migration 000230 reserved all surviving queue identities.
                // An arbitrary path or suffix cannot replace exact tenant,
                // owner and namespace evidence, even for the FIRST delete.
                tracing::warn!(candidate_id = %candidate.candidate_id, %tenant_id,
                    "artifact data GC retained a candidate without exact physical publication evidence");
                transaction.commit().await.map_err(storage_error)?;
                return Ok(None);
            }
            Some(_) => return Err(storage_error("unknown physical key state")),
        };

        match state.as_str() {
            "queued" => {
                if delete_started_at.is_some() {
                    return Err(ArtifactDataError::Storage(
                        "queued artifact data object GC candidate has a delete start timestamp"
                            .to_string(),
                    ));
                }
            }
            "deleting" => {
                let delete_started_at = delete_started_at.ok_or_else(|| {
                    ArtifactDataError::Storage(
                        "deleting artifact data object GC candidate has no delete start timestamp"
                            .to_string(),
                    )
                })?;
                let stale_at = delete_started_at
                    .checked_add_signed(Duration::seconds(
                        ARTIFACT_OBJECT_GC_CLAIM_LEASE_SECONDS,
                    ))
                    .ok_or_else(|| {
                        ArtifactDataError::Storage(
                            "artifact data object GC claim lease exceeds the supported timestamp range"
                                .to_string(),
                        )
                    })?;
                if claimed_at < stale_at {
                    transaction.commit().await.map_err(storage_error)?;
                    return Ok(None);
                }
            }
            other => {
                return Err(ArtifactDataError::Storage(format!(
                    "unknown artifact data object GC candidate state `{other}`"
                )));
            }
        }

        // A queue row is an intent, not proof of unreachability. Recheck
        // live object metadata under the namespace fence before granting
        // the external deletion authority, including on reclaimed claims.
        let live_reference = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 AS present FROM module_artifact_data_objects
                     WHERE tenant_id = {} AND storage_key = {} LIMIT 1",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(tenant_id),
                    candidate.storage_key.clone().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        if live_reference.is_some() {
            transaction.commit().await.map_err(storage_error)?;
            return Ok(None);
        }

        let chunk_reference = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 AS present FROM module_artifact_data_object_upload_chunks
                     WHERE tenant_id = {} AND storage_key = {} LIMIT 1",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(tenant_id),
                    candidate.storage_key.clone().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        if chunk_reference.is_some() {
            transaction.commit().await.map_err(storage_error)?;
            return Ok(None);
        }

        let snapshot_reference = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT COUNT(*) AS reference_count
                     FROM module_artifact_data_snapshot_objects snapshot_object
                     JOIN module_artifact_data_snapshots snapshot
                       ON snapshot.tenant_id = snapshot_object.tenant_id
                      AND snapshot.snapshot_id = snapshot_object.snapshot_id
                     WHERE snapshot_object.tenant_id = {}
                       AND (
                         (snapshot_object.source_storage_key = {}
                           AND snapshot.status = 'staging')
                         OR
                         (snapshot_object.snapshot_storage_key = {}
                           AND snapshot.status IN ('staging', 'ready', 'collecting'))
                       )",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![
                    backend.uuid_value(tenant_id),
                    candidate.storage_key.clone().into(),
                    candidate.storage_key.clone().into(),
                ],
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                ArtifactDataError::Storage("snapshot reference query returned no row".to_string())
            })?;
        let reference_count: i64 = snapshot_reference
            .try_get("", "reference_count")
            .map_err(storage_error)?;
        if reference_count != 0 {
            transaction.commit().await.map_err(storage_error)?;
            return Ok(None);
        }

        let claimed_revision = revision.checked_add(1).ok_or_else(|| {
            ArtifactDataError::Storage(
                "artifact data object GC candidate revision overflow".to_string(),
            )
        })?;
        let claimed = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_data_object_gc_candidates
                     SET state = 'deleting', revision = {}, delete_started_at = {}
                     WHERE tenant_id = {} AND candidate_id = {} AND storage_key = {}
                       AND state = {} AND revision = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                ),
                vec![
                    revision_value(claimed_revision)?,
                    backend.datetime_value(claimed_at),
                    backend.uuid_value(tenant_id),
                    backend.uuid_value(candidate.candidate_id),
                    candidate.storage_key.clone().into(),
                    state.into(),
                    revision_value(revision)?,
                ],
            ))
            .await
            .map_err(storage_error)?;
        if claimed.rows_affected() != 1 {
            return Err(ArtifactDataError::Storage(
                "artifact data object GC candidate changed while its collection claim was recorded"
                    .to_string(),
            ));
        }

        if !key_retired {
            retire_private_object_key(
                &transaction,
                tenant_id,
                candidate.scope.data_owner_id,
                candidate.scope.namespace_instance_id,
                &candidate.storage_key,
            )
            .await?;
        }

        transaction.commit().await.map_err(storage_error)?;
        Ok(Some(claimed_revision))
    }

    async fn complete_candidate(
        &self,
        tenant_id: Uuid,
        candidate: &ArtifactDataObjectGcCandidate,
        claimed_revision: u64,
    ) -> Result<(), ArtifactDataError> {
        let transaction: DatabaseTransaction = self.db.begin().await.map_err(storage_error)?;
        configure_tenant_scope(&transaction, tenant_id).await?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let deleted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "DELETE FROM module_artifact_data_object_gc_candidates
                     WHERE tenant_id = {} AND candidate_id = {} AND storage_key = {}
                       AND state = 'deleting' AND revision = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(tenant_id),
                    backend.uuid_value(candidate.candidate_id),
                    candidate.storage_key.clone().into(),
                    revision_value(claimed_revision)?,
                ],
            ))
            .await
            .map_err(storage_error)?;
        if deleted.rows_affected() != 1 {
            return Err(ArtifactDataError::Storage(
                "artifact data object GC candidate changed after its claimed external delete; completion was not recorded"
                    .to_string(),
            ));
        }
        transaction.commit().await.map_err(storage_error)?;
        Ok(())
    }
}

async fn gc_database_clock(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<DateTime<Utc>, ArtifactDataError> {
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT {} AS checked_at", backend.lease_now_sql()),
        ))
        .await
        .map_err(storage_error)?
        .ok_or_else(|| storage_error("artifact data GC database clock unavailable"))?;
    backend
        .datetime_from_row(&row, "checked_at")
        .map_err(storage_error)
}

struct ArtifactDataObjectGcCandidate {
    candidate_id: Uuid,
    scope: ArtifactDataScope,
    storage_key: String,
}

fn artifact_data_object_gc_candidate_from_row(
    row: sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<ArtifactDataObjectGcCandidate, ArtifactDataError> {
    let data_contract_revision: i64 = row
        .try_get("", "data_contract_revision")
        .map_err(storage_error)?;
    let policy_revision: i64 = row.try_get("", "policy_revision").map_err(storage_error)?;
    let scope = ArtifactDataScope {
        tenant_id: uuid_from_row(&row, "tenant_id", backend)?,
        data_owner_id: uuid_from_row(&row, "data_owner_id", backend)?,
        namespace_instance_id: uuid_from_row(&row, "namespace_instance_id", backend)?,
        data_contract_digest: row
            .try_get("", "data_contract_digest")
            .map_err(storage_error)?,
        module_slug: row.try_get("", "module_slug").map_err(storage_error)?,
        data_contract_revision: u64::try_from(data_contract_revision)
            .map_err(|_| ArtifactDataError::InvalidObject)?,
        policy_revision: u64::try_from(policy_revision)
            .map_err(|_| ArtifactDataError::InvalidObject)?,
    };
    scope.validate()?;
    Ok(ArtifactDataObjectGcCandidate {
        candidate_id: uuid_from_row(&row, "candidate_id", backend)?,
        scope,
        storage_key: row.try_get("", "storage_key").map_err(storage_error)?,
    })
}
