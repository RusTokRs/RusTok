use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use uuid::Uuid;

use crate::ModuleOperationStatus;
use crate::backend::SupportedBackend;

/// Maximum number of attention-needed operations returned per tenant query.
pub const MAX_FAILED_OPERATIONS_FOR_TENANT: u32 = 200;

/// Maximum number of stale lifecycle operations reconciled by one reaper
/// invocation. The watchdog repeats bounded passes instead of holding one
/// unbounded maintenance transaction.
pub const MAX_STALE_MODULE_OPERATIONS_PER_REAP: usize = 100;

/// Duration for the journal claim's liveness checks. Expiry prevents further
/// journal advances, but does not prove an external hook stopped: expired
/// journal claims remain as fences until explicitly reconciled.
pub const STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS: i64 = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleOperationRequest {
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub requested_enabled: bool,
    pub previous_effective_enabled: bool,
    pub requested_by: Option<String>,
    pub trace_id: Option<String>,
    pub correlation_id: String,
    pub idempotency_key: Option<Uuid>,
    /// Original failed operation for recovery commands; part of replay identity.
    pub recovery_source_id: Option<Uuid>,
    /// Lifecycle commands bind this precondition into the durable
    /// idempotency identity. New executor and recovery commands always carry
    /// a revision; `None` exists only for legacy journal rows and direct
    /// store callers that predate the unified claim/CAS pipeline.
    pub expected_revision: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleOperationRecord {
    pub id: Uuid,
}

/// Result of recording a lifecycle command with a caller-supplied idempotency
/// key. A replay must not dispatch the lifecycle hook a second time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleOperationRecordOutcome {
    Recorded(ModuleOperationRecord),
    Replayed(ModuleOperationRecord),
}

/// Durable lifecycle journal data exposed without leaking server ORM entities
/// into the module control-plane contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleOperationSnapshot {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub requested_enabled: bool,
    pub previous_effective_enabled: bool,
    pub status: ModuleOperationStatus,
    pub requested_by: Option<String>,
    pub trace_id: Option<String>,
    pub correlation_id: Option<String>,
    pub idempotency_key: Option<Uuid>,
    pub recovery_source_id: Option<Uuid>,
    pub expected_revision: Option<u64>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Outcome of one bounded stale-operation reconciliation pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaleModuleOperationReapReport {
    /// Candidate rows inspected in this pass.
    pub scanned: usize,
    /// `Validated`/`Running` rows without a live matching lease, moved to
    /// `orphaned`; external work may still be running.
    pub orphaned: usize,
    /// `CommittedHookPending` rows whose post-commit hook outcome could not
    /// be proven after the lease expired; moved to `committed_hook_failed`.
    /// A retained claim still blocks retry.
    pub committed_hook_unknown: usize,
    /// Reserved compatibility counter. This reaper does not release claims.
    pub released_claims: usize,
}

impl StaleModuleOperationReapReport {
    /// Whether this pass changed any operation or aggregate claim. A scan
    /// that only observed live claims is intentionally not a change.
    pub const fn has_changes(self) -> bool {
        self.orphaned > 0 || self.committed_hook_unknown > 0 || self.released_claims > 0
    }
}

/// Opaque, process-local continuation for a bounded lifecycle reaper scan.
/// It is returned only after the page transaction commits. Do not move it
/// between databases; losing it on restart merely restarts the traversal.
#[derive(Clone, Debug)]
pub struct ModuleOperationReapCursor {
    backend: SupportedBackend,
    key: String,
}

#[derive(Debug, Error)]
pub enum ModuleOperationStoreError {
    #[error("module operation store database error: {0}")]
    Database(String),
    #[error("module operation store unique constraint violation: {0}")]
    UniqueViolation(String),
    #[error("module operation `{0}` was not found")]
    OperationNotFound(Uuid),
    #[error(
        "module operation `{operation_id}` cannot transition from `{current}` to `{requested}`"
    )]
    InvalidStatusTransition {
        operation_id: Uuid,
        current: ModuleOperationStatus,
        requested: ModuleOperationStatus,
    },
    #[error("module `{0}` is not enabled for this tenant")]
    ModuleNotEnabled(String),
    #[error("module operation idempotency key was reused for a different command")]
    IdempotencyConflict,
    #[error("module operation idempotency key is required")]
    MissingIdempotencyKey,
    #[error("SQLite tenant or module operation identity is missing, unsupported, or ambiguous")]
    UnverifiableSqliteIdentity,
}

/// Owner-owned persistence for lifecycle operation journaling.
///
/// The generic connection parameter retains the caller's transaction boundary.
pub struct ModuleOperationJournal;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantModuleStateRequest {
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TenantModuleStateRecord {
    pub id: Uuid,
    /// Tenant enablement intent recorded after this operation, or `None`
    /// when the tenant has recorded no intent and the module inherits the
    /// platform default.
    pub enabled: Option<bool>,
    /// Tenant enablement intent recorded before this operation, or `None`
    /// when none was recorded (no `tenant_modules` row existed, or the row
    /// carried settings without intent). (Previously the insert path
    /// fabricated `!enabled` here, inventing a predecessor state that never
    /// existed.)
    pub previous_enabled: Option<bool>,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TenantModuleSettingsRequest {
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub settings: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantModuleSettingsRecord {
    pub id: Uuid,
    pub module_slug: String,
    /// Recorded tenant enablement intent after the save, or `None` when the
    /// row carries settings without intent (platform default applies).
    pub enabled: Option<bool>,
    pub settings: serde_json::Value,
}

/// Durable concurrency snapshot for one static module lifecycle aggregate.
/// The aggregate exists independently from the `tenant_modules` override
/// projection, so an inherited/default state has revision zero until its first
/// lifecycle command claims the aggregate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticTenantLifecycleSnapshot {
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub revision: u64,
    pub active_idempotency_key: Option<Uuid>,
}

/// Result of admitting one static lifecycle operation to its aggregate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StaticTenantLifecycleClaim {
    Acquired(StaticTenantLifecycleSnapshot),
    AlreadyHeld(StaticTenantLifecycleSnapshot),
}

/// Database-clock view of the aggregate claim used only by stale-operation
/// reconciliation in this owner module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StaticTenantLifecycleClaimState {
    active_idempotency_key: Option<Uuid>,
    is_journal: bool,
    expired: bool,
}

#[derive(Debug, Error)]
pub enum StaticTenantLifecycleStoreError {
    #[error("static module lifecycle store database error: {0}")]
    Database(String),
    #[error(
        "static module lifecycle revision conflict for `{module_slug}`: expected {expected}, current {current}"
    )]
    RevisionConflict {
        module_slug: String,
        expected: u64,
        current: u64,
    },
    #[error("static module lifecycle operation is already active for `{module_slug}`")]
    OperationInProgress { module_slug: String },
    #[error("static module lifecycle revision overflow for `{0}")]
    RevisionOverflow(String),
    #[error("static module lifecycle state is inconsistent for `{0}")]
    InconsistentState(String),
}

/// Owner-owned persistence for a tenant's explicit module state row.
pub struct TenantModuleStateStore;

/// Owner-owned persistence for the static module lifecycle revision aggregate.
pub struct StaticTenantLifecycleStore;

impl ModuleOperationJournal {
    pub async fn find<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<Option<ModuleOperationSnapshot>, ModuleOperationStoreError> {
        Self::find_operation(db, operation_id, None).await
    }

    pub(crate) async fn find_for_tenant<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        operation_id: Uuid,
    ) -> Result<Option<ModuleOperationSnapshot>, ModuleOperationStoreError> {
        Self::find_operation(db, operation_id, Some(tenant_id)).await
    }

    async fn find_operation<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<ModuleOperationSnapshot>, ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let operation_keys = crate::backend::sqlite_uuid_keys("?2", "?1");
        let tenant_keys = crate::backend::sqlite_uuid_keys(
            "candidate.tenant_canonical",
            "candidate.tenant_native",
        );
        let sqlite_tenant_filter = if tenant_id.is_some() {
            let keys = crate::backend::sqlite_uuid_keys("?4", "?3");
            format!(" AND tenant_id COLLATE NOCASE IN ({keys})")
        } else {
            String::new()
        };
        let sql = match backend {
            SupportedBackend::Postgres => {
                let tenant_filter = if tenant_id.is_some() {
                    " AND tenant_id = $2"
                } else {
                    ""
                };
                format!("{} WHERE id = $1{tenant_filter}", operation_select_sql())
            }
            SupportedBackend::Sqlite => format!(
                "WITH selected AS (SELECT * FROM module_operations WHERE id COLLATE NOCASE IN ({operation_keys}){sqlite_tenant_filter} LIMIT 2), \
                decoded AS (SELECT selected.*, CASE \
                  WHEN typeof(tenant_id) = 'blob' AND length(tenant_id) = 16 THEN tenant_id \
                  WHEN typeof(tenant_id) = 'text' THEN unhex(replace(replace(replace(replace(lower(tenant_id), 'urn:uuid:', ''), '{{', ''), '}}', ''), '-', '')) \
                  ELSE NULL END AS tenant_native FROM selected), \
                candidate AS (SELECT decoded.*, lower(substr(hex(tenant_native), 1, 8) || '-' || substr(hex(tenant_native), 9, 4) || '-' || \
                  substr(hex(tenant_native), 13, 4) || '-' || substr(hex(tenant_native), 17, 4) || '-' || substr(hex(tenant_native), 21, 12)) AS tenant_canonical FROM decoded) \
                SELECT candidate.*, candidate.module_slug AS matched_module, \
                (SELECT COUNT(*) FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})) AS parent_count, \
                (candidate.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1)) AS matches_parent, \
                (EXISTS(SELECT 1 FROM module_operations WHERE tenant_id = candidate.tenant_native) AND \
                 EXISTS(SELECT 1 FROM module_operations WHERE typeof(tenant_id) = 'text' AND tenant_id COLLATE NOCASE IN ({tenant_keys}))) AS mixed_identity, \
                EXISTS(SELECT 1 FROM module_operations orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity, \
                (candidate.tenant_id COLLATE NOCASE IN ({tenant_keys})) AS tenant_supported, \
                typeof(candidate.tenant_native) AS native_storage, length(candidate.tenant_native) AS native_length, \
                typeof(candidate.id) AS operation_id_storage, \
                typeof(candidate.idempotency_key) AS idempotency_key_storage FROM candidate"
            ),
        };
        let mut values = vec![operation_id.into()];
        if matches!(backend, SupportedBackend::Sqlite) {
            values.push(operation_id.to_string().into());
        }
        if let Some(tenant_id) = tenant_id {
            values.push(tenant_id.into());
            if matches!(backend, SupportedBackend::Sqlite) {
                values.push(tenant_id.to_string().into());
            }
        }
        let mut rows = db
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(database_error)?;
        if rows.len() > 1 {
            return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
        }
        let Some(row) = rows.pop() else {
            return Ok(None);
        };
        if matches!(backend, SupportedBackend::Sqlite) {
            if !validate_sqlite_journal_identity(&row)? {
                return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
            }
            let supported: Option<bool> = row
                .try_get("", "tenant_supported")
                .map_err(database_error)?;
            let native_storage: String =
                row.try_get("", "native_storage").map_err(database_error)?;
            let native_length: Option<i64> =
                row.try_get("", "native_length").map_err(database_error)?;
            if supported != Some(true) || native_storage != "blob" || native_length != Some(16) {
                return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
            }
            let storage: String = row
                .try_get("", "operation_id_storage")
                .map_err(database_error)?;
            if storage != "blob" {
                return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
            }
            let key_storage: String = row
                .try_get("", "idempotency_key_storage")
                .map_err(database_error)?;
            if key_storage != "blob" && key_storage != "null" {
                return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
            }
        }
        Ok(Some(operation_snapshot(backend, row)?))
    }

    /// Lists operations needing operator attention for one tenant: hard
    /// failures, orphaned operations, and state-committed operations with
    /// failed post-hooks. Bounded to the most recent
    /// `MAX_FAILED_OPERATIONS_FOR_TENANT` rows.
    pub async fn failed_for_tenant<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: Option<&str>,
    ) -> Result<Vec<ModuleOperationSnapshot>, ModuleOperationStoreError> {
        Self::failed_for_tenant_with_limit(
            db,
            tenant_id,
            module_slug,
            MAX_FAILED_OPERATIONS_FOR_TENANT as usize,
        )
        .await
    }

    pub(crate) async fn failed_for_tenant_with_limit<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ModuleOperationSnapshot>, ModuleOperationStoreError> {
        let limit = limit.min(MAX_FAILED_OPERATIONS_FOR_TENANT as usize);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let statuses = format!(
            "status IN ('{}', '{}', '{}')",
            ModuleOperationStatus::Failed.as_str(),
            ModuleOperationStatus::CommittedHookFailed.as_str(),
            ModuleOperationStatus::Orphaned.as_str()
        );
        if matches!(backend, SupportedBackend::Sqlite) {
            let tenant_keys = crate::backend::sqlite_uuid_keys("?2", "?1");
            let sql = format!(
                "WITH identity AS (SELECT COUNT(*) AS parent_count FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})), \
                 matched AS (SELECT * FROM module_operations WHERE tenant_id COLLATE NOCASE IN ({tenant_keys}) AND {statuses} \
                 AND (?3 IS NULL OR module_slug = ?3) ORDER BY created_at DESC, id DESC LIMIT {limit}) \
                 SELECT matched.*, matched.module_slug AS matched_module, identity.parent_count, \
                 (matched.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1)) AS matches_parent, \
                 (EXISTS(SELECT 1 FROM module_operations WHERE tenant_id COLLATE NOCASE = ?1) AND EXISTS(SELECT 1 FROM module_operations WHERE tenant_id COLLATE NOCASE = ?2)) AS mixed_identity, \
                 EXISTS(SELECT 1 FROM module_operations orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity, \
                 typeof(matched.id) AS operation_id_storage, typeof(matched.idempotency_key) AS idempotency_key_storage \
                 FROM identity LEFT JOIN matched ON TRUE ORDER BY matched.created_at DESC, matched.id DESC"
            );
            let rows = db
                .query_all_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    sql,
                    vec![
                        tenant_id.into(),
                        tenant_id.to_string().into(),
                        module_slug.map(str::to_owned).into(),
                    ],
                ))
                .await
                .map_err(database_error)?;
            let mut operations = Vec::with_capacity(rows.len());
            for row in rows {
                if !validate_sqlite_journal_identity(&row)? {
                    continue;
                }
                let storage: String = row
                    .try_get("", "operation_id_storage")
                    .map_err(database_error)?;
                if storage != "blob" {
                    return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
                }
                let key_storage: String = row
                    .try_get("", "idempotency_key_storage")
                    .map_err(database_error)?;
                if key_storage != "blob" && key_storage != "null" {
                    return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
                }
                operations.push(operation_snapshot(backend, row)?);
            }
            return Ok(operations);
        }
        let (sql, values) = match module_slug {
            Some(module_slug) => (
                format!(
                    "{} WHERE tenant_id = $1 AND {statuses} AND module_slug = $2 ORDER BY created_at DESC, id DESC LIMIT {limit}",
                    operation_select_sql()
                ),
                vec![tenant_id.into(), module_slug.into()],
            ),
            None => (
                format!(
                    "{} WHERE tenant_id = $1 AND {statuses} ORDER BY created_at DESC, id DESC LIMIT {limit}",
                    operation_select_sql()
                ),
                vec![tenant_id.into()],
            ),
        };
        db.query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await
        .map_err(database_error)?
        .into_iter()
        .map(|row| operation_snapshot(backend, row))
        .collect()
    }

    pub(crate) async fn record_idempotent<C: ConnectionTrait>(
        db: &C,
        request: ModuleOperationRequest,
    ) -> Result<ModuleOperationRecordOutcome, ModuleOperationStoreError> {
        let idempotency_key = request
            .idempotency_key
            .ok_or(ModuleOperationStoreError::MissingIdempotencyKey)?;
        if let Some(existing) =
            Self::find_by_idempotency_key(db, request.tenant_id, idempotency_key).await?
        {
            return replay_or_conflict(&request, existing);
        }

        match Self::record(db, request.clone()).await {
            Ok(record) => Ok(ModuleOperationRecordOutcome::Recorded(record)),
            Err(error @ ModuleOperationStoreError::UniqueViolation(_)) => {
                if let Some(existing) =
                    Self::find_by_idempotency_key(db, request.tenant_id, idempotency_key).await?
                {
                    replay_or_conflict(&request, existing)
                } else {
                    Err(error)
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Returns a prior matching command before transient state validation.
    /// This makes a completed or failed command replay stable even if the
    /// tenant state changes after its first execution.
    pub(crate) async fn replay_idempotent<C: ConnectionTrait>(
        db: &C,
        request: &ModuleOperationRequest,
    ) -> Result<Option<ModuleOperationRecord>, ModuleOperationStoreError> {
        let idempotency_key = request
            .idempotency_key
            .ok_or(ModuleOperationStoreError::MissingIdempotencyKey)?;
        Self::find_by_idempotency_key(db, request.tenant_id, idempotency_key)
            .await?
            .map(|existing| match replay_or_conflict(request, existing)? {
                ModuleOperationRecordOutcome::Replayed(record) => Ok(record),
                ModuleOperationRecordOutcome::Recorded(_) => {
                    // INVARIANT: replay_or_conflict on an existing record returns either Replayed or an error, never Recorded.
                    unreachable!("existing record replays")
                }
            })
            .transpose()
    }

    /// Replays a lifecycle command before recomputing transient effective
    /// state. The caller must still use `record_idempotent` to retain the full
    /// previous-state fingerprint during the initial write.
    pub(crate) async fn replay_idempotent_command<C: ConnectionTrait>(
        db: &C,
        request: &ModuleOperationRequest,
    ) -> Result<Option<ModuleOperationSnapshot>, ModuleOperationStoreError> {
        let idempotency_key = request
            .idempotency_key
            .ok_or(ModuleOperationStoreError::MissingIdempotencyKey)?;
        let Some(existing) =
            Self::find_by_idempotency_key(db, request.tenant_id, idempotency_key).await?
        else {
            return Ok(None);
        };
        validate_replay_command(request, &existing)?;
        Ok(Some(existing))
    }

    pub(crate) async fn record<C: ConnectionTrait>(
        db: &C,
        request: ModuleOperationRequest,
    ) -> Result<ModuleOperationRecord, ModuleOperationStoreError> {
        let id = rustok_core::generate_id();
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let expected_revision = request
            .expected_revision
            .map(i64::try_from)
            .transpose()
            .map_err(|_| {
                ModuleOperationStoreError::Database(
                    "module lifecycle expected revision exceeds storage range".to_string(),
                )
            })?;
        let tenant_keys = crate::backend::sqlite_uuid_keys("?13", "?2");
        let sql = match backend {
            SupportedBackend::Postgres => render_parameters(
                "INSERT INTO module_operations (id, tenant_id, module_slug, requested_enabled, previous_effective_enabled, status, requested_by, trace_id, correlation_id, idempotency_key, expected_revision, recovery_source_id, error_message) VALUES ({1}, {2}, {3}, {4}, {5}, {6}, {7}, {8}, {9}, {10}, {11}, {12}, NULL)",
                backend,
            ),
            SupportedBackend::Sqlite => format!(
                "INSERT INTO module_operations (id, tenant_id, module_slug, requested_enabled, previous_effective_enabled, status, requested_by, trace_id, correlation_id, idempotency_key, expected_revision, recovery_source_id, error_message) \
                SELECT ?1, parent.id, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL \
                FROM tenant_identity_keys parent WHERE parent.id COLLATE NOCASE IN ({tenant_keys}) \
                AND (SELECT COUNT(*) FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})) = 1 \
                AND NOT EXISTS (SELECT 1 FROM module_operations o WHERE o.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND o.tenant_id != parent.id)"
            ),
        };
        let mut values = vec![
            id.into(),
            request.tenant_id.into(),
            request.module_slug.into(),
            request.requested_enabled.into(),
            request.previous_effective_enabled.into(),
            ModuleOperationStatus::Validated.as_str().into(),
            request.requested_by.into(),
            request.trace_id.into(),
            request.correlation_id.into(),
            request.idempotency_key.into(),
            expected_revision.into(),
            request.recovery_source_id.map(|id| id.to_string()).into(),
        ];
        if matches!(backend, SupportedBackend::Sqlite) {
            values.push(request.tenant_id.to_string().into());
        }
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(|error| {
                if backend.is_unique_violation(&error) {
                    ModuleOperationStoreError::UniqueViolation(error.to_string())
                } else {
                    ModuleOperationStoreError::Database(error.to_string())
                }
            })?;
        if result.rows_affected() != 1 {
            if matches!(backend, SupportedBackend::Sqlite) && result.rows_affected() == 0 {
                return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
            }
            return Err(ModuleOperationStoreError::Database(format!(
                "expected module operation insert to affect exactly one row, affected {}",
                result.rows_affected()
            )));
        }
        Ok(ModuleOperationRecord { id })
    }

    /// Removes a newly journaled operation that never acquired its
    /// aggregate claim. Claim contention and revision conflicts are not
    /// operation failures: retaining the row would poison the caller's
    /// idempotency key with a terminal outcome for work that never ran.
    /// The guarded delete can only remove the still-`Validated` row.
    pub(crate) async fn discard_validated<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<bool, ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let mut values = vec![
            operation_id.into(),
            ModuleOperationStatus::Validated.as_str().into(),
        ];
        let guard = sqlite_journal_identity_guard(backend, 1, operation_id, &mut values);
        let sql = render_parameters(
            "DELETE FROM module_operations WHERE id = {1} AND status = {2}",
            backend,
        );
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("{sql}{guard}"),
                values,
            ))
            .await
            .map_err(database_error)?;
        if result.rows_affected() == 0 && backend == SupportedBackend::Sqlite {
            // Distinguish ambiguity from an absent or non-validated row.
            Self::find(db, operation_id).await?;
        }
        Ok(result.rows_affected() == 1)
    }

    pub(crate) async fn find_by_idempotency_key<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        idempotency_key: Uuid,
    ) -> Result<Option<ModuleOperationSnapshot>, ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let tenant_keys = crate::backend::sqlite_uuid_keys("?3", "?1");
        let idempotency_keys = crate::backend::sqlite_uuid_keys("?4", "?2");
        let (sql, values) = match backend {
            SupportedBackend::Postgres => (
                format!(
                    "{} WHERE tenant_id = $1 AND idempotency_key = $2 LIMIT 1",
                    operation_select_sql()
                ),
                vec![tenant_id.into(), idempotency_key.into()],
            ),
            SupportedBackend::Sqlite => (
                format!(
                    "WITH identity AS (SELECT COUNT(*) AS parent_count FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})), \
                 matched AS (SELECT * FROM module_operations WHERE tenant_id COLLATE NOCASE IN ({tenant_keys}) AND idempotency_key COLLATE NOCASE IN ({idempotency_keys})) \
                 SELECT matched.*, matched.module_slug AS matched_module, identity.parent_count, \
                 (matched.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1)) AS matches_parent, \
                 (EXISTS(SELECT 1 FROM module_operations WHERE tenant_id COLLATE NOCASE = ?1) AND EXISTS(SELECT 1 FROM module_operations WHERE tenant_id COLLATE NOCASE = ?3)) AS mixed_identity, \
                 EXISTS(SELECT 1 FROM module_operations orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity, \
                 typeof(matched.id) AS operation_id_storage, typeof(matched.idempotency_key) AS idempotency_key_storage \
                 FROM identity LEFT JOIN matched ON TRUE LIMIT 2"
                ),
                vec![
                    tenant_id.into(),
                    idempotency_key.into(),
                    tenant_id.to_string().into(),
                    idempotency_key.to_string().into(),
                ],
            ),
        };
        let mut rows = db
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(database_error)?;
        if rows.len() > 1 {
            return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
        }
        let Some(row) = rows.pop() else {
            return Ok(None);
        };
        if matches!(backend, SupportedBackend::Sqlite) {
            if !validate_sqlite_journal_identity(&row)? {
                return Ok(None);
            }
            for column in ["operation_id_storage", "idempotency_key_storage"] {
                let storage: String = row.try_get("", column).map_err(database_error)?;
                if storage != "blob" {
                    return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
                }
            }
        }
        Ok(Some(operation_snapshot(backend, row)?))
    }

    pub(crate) async fn mark_running<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_status(
            db,
            operation_id,
            ModuleOperationStatus::Running,
            &[ModuleOperationStatus::Validated],
            None,
        )
        .await
    }

    /// Records, inside the durable state-commit transaction, that the state
    /// is in effect but the post-hook has not yet completed. Keeping this
    /// state distinct from terminal `Committed` lets recovery distinguish a
    /// crashed post-commit owner from a fully successful operation.
    pub(crate) async fn mark_committed_hook_pending<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_status(
            db,
            operation_id,
            ModuleOperationStatus::CommittedHookPending,
            &[ModuleOperationStatus::Running],
            None,
        )
        .await
    }

    pub(crate) async fn mark_committed<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_status(
            db,
            operation_id,
            ModuleOperationStatus::Committed,
            &[
                ModuleOperationStatus::Validated,
                ModuleOperationStatus::Running,
                // The normal executor reaches terminal success only after
                // its post-hook succeeds.
                ModuleOperationStatus::CommittedHookPending,
                // Post-hook recovery resolves a committed-but-hook-failed
                // operation once the hook finally succeeds.
                ModuleOperationStatus::CommittedHookFailed,
            ],
            None,
        )
        .await
    }

    /// Terminal commit that also stores the exact serialized result the
    /// original caller received, in the same update as the status
    /// transition, so an idempotent replay can return operation-time
    /// evidence instead of reconstructing a response from current state.
    /// Accepts the same predecessor states as [`Self::mark_committed`].
    pub(crate) async fn mark_committed_with_result<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        result_snapshot: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        let allowed_from_sql = [
            ModuleOperationStatus::Validated,
            ModuleOperationStatus::Running,
            ModuleOperationStatus::CommittedHookPending,
            ModuleOperationStatus::CommittedHookFailed,
        ]
        .iter()
        .map(|status| format!("'{}'", status.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let sql = format!(
            "UPDATE module_operations SET status = {{1}}, result_snapshot = {{2}}, \
             updated_at = {{now}} WHERE id = {{3}} AND status IN ({allowed_from_sql})"
        );
        let mut values = vec![
            ModuleOperationStatus::Committed.as_str().into(),
            result_snapshot.into(),
            operation_id.into(),
        ];
        let guard = sqlite_journal_identity_guard(backend, 3, operation_id, &mut values);
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("{}{guard}", render_parameters(&sql, backend)),
                values,
            ))
            .await
            .map_err(|error| ModuleOperationStoreError::Database(error.to_string()))?;
        if result.rows_affected() != 1 {
            let current = Self::find(db, operation_id)
                .await?
                .ok_or(ModuleOperationStoreError::OperationNotFound(operation_id))?;
            return Err(ModuleOperationStoreError::InvalidStatusTransition {
                operation_id,
                current: current.status,
                requested: ModuleOperationStatus::Committed,
            });
        }
        Ok(())
    }

    /// Returns the stored serialized result for an operation, or `None` for
    /// rows committed before result snapshots existed (or through journal
    /// paths that do not produce a caller result). The payload shape is
    /// owned by the executor's result contract; the journal stores it
    /// opaquely.
    pub async fn result_snapshot<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<Option<String>, ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let mut values = vec![operation_id.into()];
        let guard = sqlite_journal_identity_guard(backend, 1, operation_id, &mut values);
        let sql = render_parameters(
            "SELECT result_snapshot FROM module_operations WHERE id = {1}",
            backend,
        );
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("{sql}{guard}"),
                values,
            ))
            .await
            .map_err(|error| ModuleOperationStoreError::Database(error.to_string()))?;
        let Some(row) = row else {
            if backend == SupportedBackend::Sqlite {
                Self::find(db, operation_id).await?;
            }
            return Err(ModuleOperationStoreError::OperationNotFound(operation_id));
        };
        row.try_get("", "result_snapshot")
            .map_err(|error| ModuleOperationStoreError::Database(error.to_string()))
    }

    /// Records that the operation's state commit is durable but its post-hook
    /// failed. It is reachable only from `CommittedHookPending`; terminal
    /// `Committed` operations are never rewritten after their state applied.
    pub(crate) async fn mark_committed_hook_failed<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        error_message: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_status(
            db,
            operation_id,
            ModuleOperationStatus::CommittedHookFailed,
            &[ModuleOperationStatus::CommittedHookPending],
            Some(error_message),
        )
        .await
    }

    /// Resolves an original operation whose post-hook has now succeeded via
    /// recovery. Accepts the typed `CommittedHookFailed` state and the
    /// legacy pre-split shape (`Failed` with a `post-hook:` message), which
    /// `mark_committed` deliberately does not: a plain `Failed` operation
    /// never committed its state and must never be rewritten to
    /// `Committed`. Returns `false` when the row exists but is in neither
    /// resolvable shape.
    pub(crate) async fn resolve_post_hook_failure<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<bool, ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let sql_template = "UPDATE module_operations SET status = {1}, updated_at = {now} \
             WHERE id = {2} AND (status = {3} OR (status = {4} AND error_message LIKE 'post-hook:%'))";
        let mut values = vec![
            ModuleOperationStatus::Committed.as_str().into(),
            operation_id.into(),
            ModuleOperationStatus::CommittedHookFailed.as_str().into(),
            ModuleOperationStatus::Failed.as_str().into(),
        ];
        let guard = sqlite_journal_identity_guard(backend, 2, operation_id, &mut values);
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("{}{guard}", render_parameters(sql_template, backend)),
                values,
            ))
            .await
            .map_err(|error| ModuleOperationStoreError::Database(error.to_string()))?;
        if result.rows_affected() == 1 {
            return Ok(true);
        }
        Self::find(db, operation_id)
            .await?
            .ok_or(ModuleOperationStoreError::OperationNotFound(operation_id))?;
        Ok(false)
    }

    pub(crate) async fn mark_failed<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        error_message: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_status(
            db,
            operation_id,
            ModuleOperationStatus::Failed,
            &[
                ModuleOperationStatus::Validated,
                ModuleOperationStatus::Running,
            ],
            Some(error_message),
        )
        .await
    }

    async fn mark_orphaned<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        error_message: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_status(
            db,
            operation_id,
            ModuleOperationStatus::Orphaned,
            &[
                ModuleOperationStatus::Validated,
                ModuleOperationStatus::Running,
            ],
            Some(error_message),
        )
        .await
    }

    // Raw journal mutation is exposed only to integration fixtures. Production
    // callers must use the owner lifecycle service, which pairs these changes
    // with admission, claim ownership, and the relevant transaction.
    #[cfg(feature = "test-support")]
    pub async fn record_for_test<C: ConnectionTrait>(
        db: &C,
        request: ModuleOperationRequest,
    ) -> Result<ModuleOperationRecord, ModuleOperationStoreError> {
        Self::record(db, request).await
    }

    #[cfg(feature = "test-support")]
    pub async fn record_idempotent_for_test<C: ConnectionTrait>(
        db: &C,
        request: ModuleOperationRequest,
    ) -> Result<ModuleOperationRecordOutcome, ModuleOperationStoreError> {
        Self::record_idempotent(db, request).await
    }

    #[cfg(feature = "test-support")]
    pub async fn mark_running_for_test<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_running(db, operation_id).await
    }

    #[cfg(feature = "test-support")]
    pub async fn mark_committed_hook_pending_for_test<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_committed_hook_pending(db, operation_id).await
    }

    #[cfg(feature = "test-support")]
    pub async fn mark_committed_for_test<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_committed(db, operation_id).await
    }

    #[cfg(feature = "test-support")]
    pub async fn mark_committed_with_result_for_test<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        snapshot: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_committed_with_result(db, operation_id, snapshot).await
    }

    #[cfg(feature = "test-support")]
    pub async fn mark_committed_hook_failed_for_test<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        error: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_committed_hook_failed(db, operation_id, error).await
    }

    #[cfg(feature = "test-support")]
    pub async fn mark_failed_for_test<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        error: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        Self::mark_failed(db, operation_id, error).await
    }

    #[cfg(feature = "test-support")]
    pub async fn resolve_post_hook_failure_for_test<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
    ) -> Result<bool, ModuleOperationStoreError> {
        Self::resolve_post_hook_failure(db, operation_id).await
    }

    /// Reconciles one bounded batch of lifecycle operations whose journal
    /// has not advanced within the aggregate claim lease.
    ///
    /// Journal age alone never proves abandonment while a matching claim is
    /// still live: long hooks heartbeat the claim without touching the
    /// operation row. A stale pre-commit operation is orphaned only when its
    /// claim is absent, belongs to another command, or has expired. A stale
    /// `CommittedHookPending` operation without a live matching claim has an
    /// unknown post-hook outcome, so it enters the existing committed-hook
    /// recovery path instead of being reported as successfully completed.
    /// History and failures that already require operator reconciliation
    /// are excluded before the page limit. All their claims remain fenced:
    /// lease expiry does not prove external effects stopped.
    /// This convenience method starts a new scan each time. Repeated polling
    /// must use `reap_stale_page` and retain its continuation instead.
    pub async fn reap_stale(
        db: &DatabaseConnection,
        limit: usize,
    ) -> Result<StaleModuleOperationReapReport, ModuleOperationStoreError> {
        Self::reap_stale_page(db, limit, None)
            .await
            .map(|(report, _)| report)
    }

    /// Reconciles one page and returns the next continuation, or `None` when
    /// the scan reaches its end. Call again with `None` to begin a new cycle.
    /// A cursor advances only after commit, and a failed page must be retried
    /// with the previous cursor. IDs provide a stable order independent of
    /// status/heartbeat changes. Rows skipped due to locks are revisited after
    /// wraparound; fairness still requires successful pages and unlocked rows.
    pub async fn reap_stale_page(
        db: &DatabaseConnection,
        limit: usize,
        cursor: Option<&ModuleOperationReapCursor>,
    ) -> Result<
        (
            StaleModuleOperationReapReport,
            Option<ModuleOperationReapCursor>,
        ),
        ModuleOperationStoreError,
    > {
        if limit == 0 || limit > MAX_STALE_MODULE_OPERATIONS_PER_REAP {
            return Err(ModuleOperationStoreError::Database(format!(
                "stale module operation reap limit must be between 1 and {MAX_STALE_MODULE_OPERATIONS_PER_REAP}"
            )));
        }
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let stale_predicate = match backend {
            SupportedBackend::Postgres => format!(
                "updated_at <= CURRENT_TIMESTAMP - INTERVAL '{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds'"
            ),
            SupportedBackend::Sqlite => format!(
                "datetime(updated_at) <= datetime('now', '-{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds')"
            ),
        };
        let transaction = db.begin().await.map_err(database_error)?;
        // On Postgres, lock candidate operation rows before locking their
        // lifecycle-claim rows below. This matches the executor's durable
        // transaction order (operation status first, claim second), avoiding
        // an opposite-order deadlock while making the two observations used
        // for a reap decision atomic with respect to heartbeat/finalization.
        // SQLite has no row-lock clause; guarded status transitions remain
        // the final fence there.
        let operation_lock_clause = match backend {
            SupportedBackend::Postgres => " FOR UPDATE SKIP LOCKED",
            SupportedBackend::Sqlite => "",
        };
        if cursor.is_some_and(|cursor| cursor.backend != backend) {
            return Err(ModuleOperationStoreError::Database(
                "lifecycle reaper cursor belongs to a different database backend".to_string(),
            ));
        }
        // SQLite may store UUIDs as either text or native blobs. Prefix the
        // exact bytes with the storage class so distinct keys remain distinct;
        // the same binary ordering is used both for seeking and sorting.
        let (key_expr, order_expr, seek_expr) = match backend {
            SupportedBackend::Postgres => ("id::text", "id", "id > $1::text::uuid"),
            SupportedBackend::Sqlite => (
                "typeof(id) || ':' || hex(id)",
                "(typeof(id) || ':' || hex(id)) COLLATE BINARY",
                "(typeof(id) || ':' || hex(id)) COLLATE BINARY > ?1",
            ),
        };
        let seek = if cursor.is_some() {
            format!(" AND {seek_expr}")
        } else {
            String::new()
        };
        let values: Vec<sea_orm::Value> = cursor
            .map(|cursor| vec![cursor.key.clone().into()])
            .unwrap_or_default();
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT {key_expr} AS reap_cursor, module_operations.* FROM module_operations \
                     WHERE status IN ('validated', 'running', 'committed_hook_pending') \
                     AND {stale_predicate}{seek} \
                     ORDER BY {order_expr} ASC LIMIT {limit}{operation_lock_clause}"
                ),
                values,
            ))
            .await
            .map_err(database_error)?;
        let next_cursor = if rows.len() == limit {
            if let Some(last_row) = rows.last() {
                let key: String = last_row
                    .try_get("", "reap_cursor")
                    .map_err(database_error)?;
                Some(ModuleOperationReapCursor { backend, key })
            } else {
                None
            }
        } else {
            None
        };
        let candidates = rows
            .into_iter()
            .map(|row| operation_snapshot(backend, row))
            .collect::<Result<Vec<_>, _>>()?;

        let mut report = StaleModuleOperationReapReport::default();
        let mut validated_tenants = BTreeSet::new();
        for candidate in candidates {
            report.scanned += 1;
            if matches!(backend, SupportedBackend::Sqlite) {
                if validated_tenants.insert(candidate.tenant_id) {
                    validate_sqlite_journal_tenant(&transaction, candidate.tenant_id).await?;
                }
                // The paged scan decodes both SQLite UUID storage classes, but
                // journal mutations address the native BLOB key. Revalidate
                // the exact row in this transaction before using its ID: a
                // TEXT/BLOB collision must not update a different operation
                // (possibly for a different tenant), or release this row's
                // aggregate on that mistaken transition. Unsupported legacy
                // operation/idempotency encodings require reconciliation.
                let verified = Self::find(&transaction, candidate.id)
                    .await?
                    .ok_or(ModuleOperationStoreError::UnverifiableSqliteIdentity)?;
                if verified != candidate {
                    return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
                }
            }
            let claim_state = StaticTenantLifecycleStore::claim_state_for_update(
                &transaction,
                candidate.tenant_id,
                &candidate.module_slug,
            )
            .await
            .map_err(|error| ModuleOperationStoreError::Database(error.to_string()))?;
            let matching_claim = match (candidate.idempotency_key, claim_state.as_ref()) {
                (Some(operation_key), Some(claim_state)) => {
                    claim_state.is_journal
                        && claim_state.active_idempotency_key == Some(operation_key)
                }
                _ => false,
            };
            let matching_claim_live =
                matching_claim && claim_state.as_ref().is_some_and(|claim| !claim.expired);

            match candidate.status {
                ModuleOperationStatus::Validated | ModuleOperationStatus::Running => {
                    if matching_claim_live {
                        continue;
                    }
                    match Self::mark_orphaned(
                        &transaction,
                        candidate.id,
                        "module operation lease expired; external effects may still be running and require reconciliation before repeating the command",
                    )
                    .await
                    {
                        Ok(()) => report.orphaned += 1,
                        Err(
                            ModuleOperationStoreError::InvalidStatusTransition { .. }
                            | ModuleOperationStoreError::OperationNotFound(_),
                        ) => continue,
                        Err(error) => return Err(error),
                    }
                }
                ModuleOperationStatus::CommittedHookPending => {
                    if matching_claim_live {
                        continue;
                    }
                    match Self::mark_committed_hook_failed(
                        &transaction,
                        candidate.id,
                        "post-commit hook outcome is unknown after lease expiry; external effects require reconciliation before any retry",
                    )
                    .await
                    {
                        Ok(()) => report.committed_hook_unknown += 1,
                        Err(
                            ModuleOperationStoreError::InvalidStatusTransition { .. }
                            | ModuleOperationStoreError::OperationNotFound(_),
                        ) => continue,
                        Err(error) => return Err(error),
                    }
                }
                // These states are excluded from the SQL candidates. None
                // grants authority to release a claim or retry a hook.
                ModuleOperationStatus::Committed
                | ModuleOperationStatus::CommittedHookFailed
                | ModuleOperationStatus::Failed => {}
                ModuleOperationStatus::Orphaned => {}
            }
        }

        transaction.commit().await.map_err(database_error)?;
        Ok((report, next_cursor))
    }

    /// Guarded status transition: the update only applies from one of
    /// `allowed_from`, and a missing or already-advanced operation is an
    /// error rather than a silently ignored no-op.
    async fn mark_status<C: ConnectionTrait>(
        db: &C,
        operation_id: Uuid,
        status: ModuleOperationStatus,
        allowed_from: &[ModuleOperationStatus],
        error_message: Option<&str>,
    ) -> Result<(), ModuleOperationStoreError> {
        let allowed_from_sql = allowed_from
            .iter()
            .map(|status| format!("'{}'", status.as_str()))
            .collect::<Vec<_>>()
            .join(", ");
        let (sql_template, mut values) = match error_message {
            Some(error_message) => (
                format!(
                    "UPDATE module_operations SET status = {{1}}, error_message = {{2}}, \
                     updated_at = {{now}} WHERE id = {{3}} AND status IN ({allowed_from_sql})"
                ),
                vec![
                    status.as_str().into(),
                    error_message.into(),
                    operation_id.into(),
                ],
            ),
            None => (
                format!(
                    "UPDATE module_operations SET status = {{1}}, updated_at = {{now}} \
                     WHERE id = {{2}} AND status IN ({allowed_from_sql})"
                ),
                vec![status.as_str().into(), operation_id.into()],
            ),
        };
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let native_parameter = values.len();
        let guard =
            sqlite_journal_identity_guard(backend, native_parameter, operation_id, &mut values);
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("{}{guard}", render_parameters(&sql_template, backend)),
                values,
            ))
            .await
            .map_err(|error| ModuleOperationStoreError::Database(error.to_string()))?;
        if result.rows_affected() != 1 {
            let current = Self::find(db, operation_id)
                .await?
                .ok_or(ModuleOperationStoreError::OperationNotFound(operation_id))?;
            return Err(ModuleOperationStoreError::InvalidStatusTransition {
                operation_id,
                current: current.status,
                requested: status,
            });
        }
        Ok(())
    }
}

impl StaticTenantLifecycleStore {
    /// Loads the owner aggregate without creating a row for inherited/default
    /// tenant state. Callers submit revision zero for that initial state.
    pub async fn snapshot<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<StaticTenantLifecycleSnapshot, StaticTenantLifecycleStoreError> {
        Self::read_persisted(db, tenant_id, module_slug)
            .await?
            .map(Ok)
            .unwrap_or_else(|| {
                Ok(StaticTenantLifecycleSnapshot {
                    tenant_id,
                    module_slug: module_slug.to_string(),
                    revision: 0,
                    active_idempotency_key: None,
                })
            })
    }

    async fn read_persisted<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticTenantLifecycleSnapshot>, StaticTenantLifecycleStoreError> {
        let slugs = BTreeSet::from([module_slug.to_string()]);
        Ok(Self::read_persisted_many(db, tenant_id, &slugs)
            .await?
            .remove(module_slug))
    }

    async fn read_persisted_many<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slugs: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, StaticTenantLifecycleSnapshot>, StaticTenantLifecycleStoreError>
    {
        if module_slugs.is_empty() {
            return Ok(BTreeMap::new());
        }
        let fallback_slug = module_slugs.iter().next().cloned().unwrap_or_default();
        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(static_lifecycle_database_error)?;
        let mut values = vec![backend.uuid_value(tenant_id)];
        if matches!(backend, SupportedBackend::Sqlite) {
            values.push(tenant_id.into());
        }
        let placeholders = module_slugs
            .iter()
            .map(|slug| {
                values.push(slug.clone().into());
                backend.placeholder(values.len())
            })
            .collect::<Vec<_>>()
            .join(", ");
        let tenant_keys = crate::backend::sqlite_uuid_keys("?1", "?2");
        let sql = match backend {
            SupportedBackend::Postgres => format!(
                "SELECT module_slug, revision, active_idempotency_key FROM module_static_tenant_lifecycle \
                 WHERE tenant_id = $1 AND module_slug IN ({placeholders})"
            ),
            SupportedBackend::Sqlite => format!(
                "WITH identity AS (SELECT COUNT(*) AS parent_count FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})) \
                 SELECT t.module_slug AS matched_module, t.module_slug, t.revision, t.active_idempotency_key, \
                 identity.parent_count, \
                 (t.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1)) AS matches_parent, \
                 (EXISTS(SELECT 1 FROM module_static_tenant_lifecycle WHERE tenant_id COLLATE NOCASE = ?1) AND \
                  EXISTS(SELECT 1 FROM module_static_tenant_lifecycle WHERE tenant_id COLLATE NOCASE = ?2)) AS mixed_identity, \
                 EXISTS(SELECT 1 FROM module_static_tenant_lifecycle orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity \
                 FROM identity LEFT JOIN module_static_tenant_lifecycle t \
                 ON t.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND t.module_slug IN ({placeholders})"
            ),
        };
        let rows = db
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(static_lifecycle_database_error)?;
        let mut snapshots = BTreeMap::new();
        for row in rows {
            if matches!(backend, SupportedBackend::Sqlite) {
                let orphaned: bool = row
                    .try_get("", "orphaned_identity")
                    .map_err(static_lifecycle_database_error)?;
                let matched =
                    crate::backend::sqlite_tenant_module_identity(&row).map_err(|_| {
                        StaticTenantLifecycleStoreError::InconsistentState(fallback_slug.clone())
                    })?;
                if orphaned {
                    return Err(StaticTenantLifecycleStoreError::InconsistentState(
                        fallback_slug.clone(),
                    ));
                }
                if !matched {
                    continue;
                }
            }
            let slug: String = row
                .try_get("", "module_slug")
                .map_err(static_lifecycle_database_error)?;
            let snapshot = static_lifecycle_snapshot_from_row(backend, row, tenant_id, &slug)?;
            if snapshots.insert(slug.clone(), snapshot).is_some() {
                return Err(StaticTenantLifecycleStoreError::InconsistentState(slug));
            }
        }
        Ok(snapshots)
    }

    /// Reads one claim for a reap decision, locking the claim row on
    /// Postgres until the caller's transaction commits. Callers must lock
    /// the operation row first to preserve the executor's lock order.
    async fn claim_state_for_update<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticTenantLifecycleClaimState>, StaticTenantLifecycleStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(static_lifecycle_database_error)?;
        // The reaper calls this on its transaction. Validate both SQLite UUID
        // forms in that same snapshot before using either one for the claim.
        if matches!(backend, SupportedBackend::Sqlite)
            && Self::read_persisted(db, tenant_id, module_slug)
                .await?
                .is_none()
        {
            return Ok(None);
        }
        let lock_clause = match backend {
            SupportedBackend::Postgres => " FOR UPDATE",
            SupportedBackend::Sqlite => "",
        };
        let tenant_keys = crate::backend::sqlite_uuid_keys("?1", "?3");
        let sql = match backend {
            SupportedBackend::Postgres => format!(
                "SELECT active_idempotency_key, claim_owner, \
                 CASE WHEN active_idempotency_key IS NOT NULL AND \
                 (active_claimed_at IS NULL OR active_claimed_at <= CURRENT_TIMESTAMP - INTERVAL '{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds') \
                 THEN 'expired' ELSE 'active' END AS claim_expiry \
                 FROM module_static_tenant_lifecycle \
                 WHERE tenant_id = $1 AND module_slug = $2 LIMIT 1{lock_clause}"
            ),
            SupportedBackend::Sqlite => format!(
                "SELECT active_idempotency_key, claim_owner, \
                 CASE WHEN active_idempotency_key IS NOT NULL AND \
                 (active_claimed_at IS NULL OR datetime(active_claimed_at) <= datetime('now', '-{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds')) \
                 THEN 'expired' ELSE 'active' END AS claim_expiry \
                 FROM module_static_tenant_lifecycle \
                 WHERE tenant_id COLLATE NOCASE IN ({tenant_keys}) AND module_slug = ?2 LIMIT 1{lock_clause}"
            ),
        };
        let mut values = vec![backend.uuid_value(tenant_id), module_slug.into()];
        if matches!(backend, SupportedBackend::Sqlite) {
            values.push(tenant_id.into());
        }
        db.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await
        .map_err(static_lifecycle_database_error)?
        .map(|row| {
            let claim_expiry: String = row
                .try_get("", "claim_expiry")
                .map_err(static_lifecycle_database_error)?;
            Ok(StaticTenantLifecycleClaimState {
                active_idempotency_key: backend
                    .optional_uuid_from_row(&row, "active_idempotency_key")
                    .map_err(static_lifecycle_database_error)?,
                is_journal: row
                    .try_get::<String>("", "claim_owner")
                    .map_err(static_lifecycle_database_error)?
                    == "journal",
                expired: match claim_expiry.as_str() {
                    "expired" => true,
                    "active" => false,
                    _ => {
                        return Err(StaticTenantLifecycleStoreError::InconsistentState(
                            module_slug.to_string(),
                        ));
                    }
                },
            })
        })
        .transpose()
    }

    /// Returns a complete aggregate snapshot for every requested static slug
    /// in one owner query. Missing rows are inherited/default state at
    /// revision zero and are represented without creating an override row.
    pub async fn snapshots<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slugs: impl IntoIterator<Item = String>,
    ) -> Result<BTreeMap<String, StaticTenantLifecycleSnapshot>, StaticTenantLifecycleStoreError>
    {
        let module_slugs = module_slugs.into_iter().collect::<BTreeSet<_>>();
        if module_slugs.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut snapshots = module_slugs
            .iter()
            .map(|module_slug| {
                (
                    module_slug.clone(),
                    StaticTenantLifecycleSnapshot {
                        tenant_id,
                        module_slug: module_slug.clone(),
                        revision: 0,
                        active_idempotency_key: None,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        snapshots.extend(Self::read_persisted_many(db, tenant_id, &module_slugs).await?);
        Ok(snapshots)
    }

    /// Admits one command only when its reviewed aggregate revision is current.
    /// The claim is durable and is cleared by its owner at a known terminal
    /// boundary. Expiry prevents further advances but does not release or
    /// transfer the fence; external hook effects may still be in flight.
    pub(crate) async fn claim<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        idempotency_key: Uuid,
    ) -> Result<StaticTenantLifecycleClaim, StaticTenantLifecycleStoreError> {
        Self::claim_inner(
            db,
            tenant_id,
            module_slug,
            expected_revision,
            idempotency_key,
            true,
        )
        .await
    }

    /// Raw aggregate fixture access; bypasses lifecycle admission and must
    /// never be enabled in a production build.
    #[cfg(feature = "test-support")]
    pub async fn claim_for_test<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        key: Uuid,
    ) -> Result<StaticTenantLifecycleClaim, StaticTenantLifecycleStoreError> {
        Self::claim(db, tenant_id, module_slug, expected_revision, key).await
    }

    /// Settings receipt reconciliation must never steal an unrelated journal
    /// claim, even if it is expired. Reconciliation transfers only a claim
    /// proven by its own durable receipt fence, in the caller's transaction.
    pub(crate) async fn claim_without_reclaim<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        claim_token: Uuid,
    ) -> Result<StaticTenantLifecycleClaim, StaticTenantLifecycleStoreError> {
        Self::claim_inner(
            db,
            tenant_id,
            module_slug,
            expected_revision,
            claim_token,
            false,
        )
        .await
    }

    async fn claim_inner<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        idempotency_key: Uuid,
        journal_owner: bool,
    ) -> Result<StaticTenantLifecycleClaim, StaticTenantLifecycleStoreError> {
        let claim_owner = if journal_owner { "journal" } else { "settings" };
        let persisted = Self::read_persisted(db, tenant_id, module_slug).await?;
        let current = persisted.clone().unwrap_or(StaticTenantLifecycleSnapshot {
            tenant_id,
            module_slug: module_slug.to_string(),
            revision: 0,
            active_idempotency_key: None,
        });
        if let Some(active_idempotency_key) = current.active_idempotency_key {
            if active_idempotency_key == idempotency_key {
                if !journal_owner
                    || !Self::journal_owns_claim(db, tenant_id, module_slug, idempotency_key)
                        .await?
                {
                    return Err(StaticTenantLifecycleStoreError::OperationInProgress {
                        module_slug: module_slug.to_string(),
                    });
                }
                if current.revision != expected_revision {
                    return Err(StaticTenantLifecycleStoreError::RevisionConflict {
                        module_slug: module_slug.to_string(),
                        expected: expected_revision,
                        current: current.revision,
                    });
                }
                return Ok(StaticTenantLifecycleClaim::AlreadyHeld(current));
            }
            // An expired journal lease does not establish that its hook or
            // remote effects have stopped. Never steal this durable fence.
            return Err(StaticTenantLifecycleStoreError::OperationInProgress {
                module_slug: module_slug.to_string(),
            });
        }
        if current.revision != expected_revision {
            return Err(StaticTenantLifecycleStoreError::RevisionConflict {
                module_slug: module_slug.to_string(),
                expected: expected_revision,
                current: current.revision,
            });
        }

        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(static_lifecycle_database_error)?;
        if persisted.is_none() {
            let mut values = vec![
                backend.uuid_value(tenant_id),
                module_slug.into(),
                i64::try_from(expected_revision)
                    .map_err(|_| {
                        StaticTenantLifecycleStoreError::RevisionOverflow(module_slug.to_string())
                    })?
                    .into(),
                backend.uuid_value(idempotency_key),
            ];
            let tenant_key = static_tenant_key_sql(
                backend,
                1,
                tenant_id,
                &mut values,
                StaticTenantRows::Lifecycle,
            );
            let sql = match backend {
                SupportedBackend::Postgres => format!(
                    "INSERT INTO module_static_tenant_lifecycle \
                    (tenant_id, module_slug, revision, active_idempotency_key, active_claimed_at, claim_owner) \
                    VALUES ($1, $2, $3, $4, clock_timestamp(), '{claim_owner}') ON CONFLICT (tenant_id, module_slug) DO NOTHING"
                ),
                SupportedBackend::Sqlite => format!(
                    "INSERT INTO module_static_tenant_lifecycle \
                    (tenant_id, module_slug, revision, active_idempotency_key, active_claimed_at, claim_owner) \
                    SELECT {tenant_key}, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), '{claim_owner}' \
                    WHERE {tenant_key} IS NOT NULL ON CONFLICT (tenant_id, module_slug) DO NOTHING"
                ),
            };
            let insert = db
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    sql,
                    values,
                ))
                .await;
            match insert {
                Ok(result) if result.rows_affected() == 1 => {
                    return Ok(StaticTenantLifecycleClaim::Acquired(
                        StaticTenantLifecycleSnapshot {
                            tenant_id,
                            module_slug: module_slug.to_string(),
                            revision: expected_revision,
                            active_idempotency_key: Some(idempotency_key),
                        },
                    ));
                }
                Ok(_) => {
                    // ON CONFLICT keeps a PostgreSQL transaction usable after
                    // a competing first insert. An absent SQLite tenant also
                    // produces zero rows and must not look like a revision.
                    let Some(refreshed) = Self::read_persisted(db, tenant_id, module_slug).await?
                    else {
                        return Err(StaticTenantLifecycleStoreError::InconsistentState(
                            module_slug.to_string(),
                        ));
                    };
                    if refreshed.active_idempotency_key == Some(idempotency_key)
                        && (!journal_owner
                            || !Self::journal_owns_claim(
                                db,
                                tenant_id,
                                module_slug,
                                idempotency_key,
                            )
                            .await?)
                    {
                        return Err(StaticTenantLifecycleStoreError::OperationInProgress {
                            module_slug: module_slug.to_string(),
                        });
                    }
                    return if refreshed.active_idempotency_key == Some(idempotency_key)
                        && refreshed.revision != expected_revision
                    {
                        Err(StaticTenantLifecycleStoreError::RevisionConflict {
                            module_slug: module_slug.to_string(),
                            expected: expected_revision,
                            current: refreshed.revision,
                        })
                    } else if refreshed.active_idempotency_key == Some(idempotency_key) {
                        Ok(StaticTenantLifecycleClaim::AlreadyHeld(refreshed))
                    } else if refreshed.active_idempotency_key.is_some() {
                        Err(StaticTenantLifecycleStoreError::OperationInProgress {
                            module_slug: module_slug.to_string(),
                        })
                    } else if refreshed.revision != expected_revision {
                        Err(StaticTenantLifecycleStoreError::RevisionConflict {
                            module_slug: module_slug.to_string(),
                            expected: expected_revision,
                            current: refreshed.revision,
                        })
                    } else {
                        Err(StaticTenantLifecycleStoreError::InconsistentState(
                            module_slug.to_string(),
                        ))
                    };
                }
                Err(error) => return Err(static_lifecycle_database_error(error)),
            }
        }

        let mut values = vec![
            backend.uuid_value(idempotency_key),
            backend.uuid_value(tenant_id),
            module_slug.into(),
            i64::try_from(expected_revision)
                .map_err(|_| {
                    StaticTenantLifecycleStoreError::RevisionOverflow(module_slug.to_string())
                })?
                .into(),
        ];
        let tenant_key = static_tenant_key_sql(
            backend,
            2,
            tenant_id,
            &mut values,
            StaticTenantRows::Lifecycle,
        );
        let sql = "UPDATE module_static_tenant_lifecycle \
            SET active_idempotency_key = {1}, active_claimed_at = {lease_now}, updated_at = {lease_now}, claim_owner = '{owner}' \
            WHERE tenant_id = {tenant} AND module_slug = {3} \
            AND revision = {4} AND active_idempotency_key IS NULL"
            .replace("{tenant}", &tenant_key)
            .replace("{owner}", claim_owner)
            .replace("{lease_now}", backend.lease_now_sql());
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                render_parameters(&sql, backend),
                values,
            ))
            .await
            .map_err(static_lifecycle_database_error)?;
        if result.rows_affected() == 1 {
            return Ok(StaticTenantLifecycleClaim::Acquired(
                StaticTenantLifecycleSnapshot {
                    tenant_id,
                    module_slug: module_slug.to_string(),
                    revision: expected_revision,
                    active_idempotency_key: Some(idempotency_key),
                },
            ));
        }

        let refreshed = Self::snapshot(db, tenant_id, module_slug).await?;
        if refreshed.active_idempotency_key == Some(idempotency_key)
            && (!journal_owner
                || !Self::journal_owns_claim(db, tenant_id, module_slug, idempotency_key).await?)
        {
            return Err(StaticTenantLifecycleStoreError::OperationInProgress {
                module_slug: module_slug.to_string(),
            });
        }
        if refreshed.active_idempotency_key == Some(idempotency_key)
            && refreshed.revision != expected_revision
        {
            Err(StaticTenantLifecycleStoreError::RevisionConflict {
                module_slug: module_slug.to_string(),
                expected: expected_revision,
                current: refreshed.revision,
            })
        } else if refreshed.active_idempotency_key == Some(idempotency_key) {
            Ok(StaticTenantLifecycleClaim::AlreadyHeld(refreshed))
        } else if refreshed.active_idempotency_key.is_some() {
            Err(StaticTenantLifecycleStoreError::OperationInProgress {
                module_slug: module_slug.to_string(),
            })
        } else {
            Err(StaticTenantLifecycleStoreError::RevisionConflict {
                module_slug: module_slug.to_string(),
                expected: expected_revision,
                current: refreshed.revision,
            })
        }
    }

    // The key alone is not sufficient: caller-supplied journal keys and
    // random settings tokens occupy different ownership domains.
    async fn journal_owns_claim<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        key: Uuid,
    ) -> Result<bool, StaticTenantLifecycleStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(static_lifecycle_database_error)?;
        let mut values = vec![
            backend.uuid_value(tenant_id),
            module_slug.into(),
            backend.uuid_value(key),
        ];
        let tenant = static_tenant_key_sql(
            backend,
            1,
            tenant_id,
            &mut values,
            StaticTenantRows::Lifecycle,
        );
        let claim = lifecycle_claim_key_sql(backend, 3, key, &mut values);
        let live = lifecycle_claim_live_sql(backend);
        let sql = format!(
            "SELECT 1 AS owned FROM module_static_tenant_lifecycle WHERE tenant_id = {tenant} AND module_slug = {{2}} AND {claim} AND claim_owner = 'journal' AND {live}"
        );
        Ok(db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                render_parameters(&sql, backend),
                values,
            ))
            .await
            .map_err(static_lifecycle_database_error)?
            .is_some())
    }

    /// Renews a still-live finite claim lease while lifecycle hooks execute.
    /// An expired or missing timestamp cannot be revived. `false` also covers a different
    /// key/revision or an inconsistent SQLite tenant identity; the caller
    /// must stop treating the claim as valid.
    pub(crate) async fn heartbeat<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        idempotency_key: Uuid,
    ) -> Result<bool, StaticTenantLifecycleStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(static_lifecycle_database_error)?;
        let mut values = vec![
            backend.uuid_value(tenant_id),
            module_slug.into(),
            i64::try_from(expected_revision)
                .map_err(|_| {
                    StaticTenantLifecycleStoreError::RevisionOverflow(module_slug.to_string())
                })?
                .into(),
            backend.uuid_value(idempotency_key),
        ];
        let tenant_key = static_tenant_key_sql(
            backend,
            1,
            tenant_id,
            &mut values,
            StaticTenantRows::Lifecycle,
        );
        let claim_key = lifecycle_claim_key_sql(backend, 4, idempotency_key, &mut values);
        let sql = match backend {
            SupportedBackend::Postgres => format!(
                "{} UPDATE module_static_tenant_lifecycle AS target \
                 SET active_claimed_at = clock_timestamp(), updated_at = clock_timestamp() \
                 FROM locked_claim locked \
                 WHERE target.tenant_id = locked.tenant_id AND target.module_slug = locked.module_slug \
                   AND locked.revision = $3 AND locked.active_idempotency_key = $4 \
                   AND locked.claim_owner = 'journal' \
                   AND locked.active_claimed_at > clock_timestamp() - INTERVAL '{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds'",
                postgres_locked_lifecycle_claim(1, 2),
            ),
            SupportedBackend::Sqlite => "UPDATE module_static_tenant_lifecycle \
                SET active_claimed_at = {now}, updated_at = {now} \
                WHERE tenant_id = {tenant} AND module_slug = {2} AND revision = {3} AND {claim} AND {live} AND claim_owner = 'journal'"
                .replace("{tenant}", &tenant_key)
                .replace("{claim}", &claim_key)
                .replace("{live}", &lifecycle_claim_live_sql(backend)),
        };
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                render_parameters(&sql, backend),
                values,
            ))
            .await
            .map_err(static_lifecycle_database_error)?;
        Ok(result.rows_affected() == 1)
    }

    /// Raw lease-heartbeat access for integration fixtures only.
    #[cfg(feature = "test-support")]
    pub async fn heartbeat_for_test<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        key: Uuid,
    ) -> Result<bool, StaticTenantLifecycleStoreError> {
        Self::heartbeat(db, tenant_id, module_slug, expected_revision, key).await
    }

    /// Advances a still-live claimed aggregate while retaining the claim for
    /// the subsequent post-hook. When called in the state transaction, a
    /// failed advance must roll back that transaction's earlier writes.
    pub(crate) async fn advance<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        idempotency_key: Uuid,
    ) -> Result<u64, StaticTenantLifecycleStoreError> {
        Self::advance_owned(
            db,
            tenant_id,
            module_slug,
            expected_revision,
            idempotency_key,
            "journal",
        )
        .await
    }

    /// Raw aggregate-advance access for integration fixtures only.
    #[cfg(feature = "test-support")]
    pub async fn advance_for_test<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        key: Uuid,
    ) -> Result<u64, StaticTenantLifecycleStoreError> {
        Self::advance(db, tenant_id, module_slug, expected_revision, key).await
    }

    pub(crate) async fn advance_settings<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        claim_token: Uuid,
    ) -> Result<u64, StaticTenantLifecycleStoreError> {
        Self::advance_owned(
            db,
            tenant_id,
            module_slug,
            expected_revision,
            claim_token,
            "settings",
        )
        .await
    }

    async fn advance_owned<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        expected_revision: u64,
        idempotency_key: Uuid,
        owner: &str,
    ) -> Result<u64, StaticTenantLifecycleStoreError> {
        let next_revision = expected_revision.checked_add(1).ok_or_else(|| {
            StaticTenantLifecycleStoreError::RevisionOverflow(module_slug.to_string())
        })?;
        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(static_lifecycle_database_error)?;
        let mut values = vec![
            i64::try_from(next_revision)
                .map_err(|_| {
                    StaticTenantLifecycleStoreError::RevisionOverflow(module_slug.to_string())
                })?
                .into(),
            backend.uuid_value(tenant_id),
            module_slug.into(),
            i64::try_from(expected_revision)
                .map_err(|_| {
                    StaticTenantLifecycleStoreError::RevisionOverflow(module_slug.to_string())
                })?
                .into(),
            backend.uuid_value(idempotency_key),
        ];
        let tenant_key = static_tenant_key_sql(
            backend,
            2,
            tenant_id,
            &mut values,
            StaticTenantRows::Lifecycle,
        );
        let claim_key = lifecycle_claim_key_sql(backend, 5, idempotency_key, &mut values);
        let sql = match backend {
            SupportedBackend::Postgres => format!(
                "{} UPDATE module_static_tenant_lifecycle AS target SET revision = $1, updated_at = clock_timestamp() \
                 FROM locked_claim locked \
                 WHERE target.tenant_id = locked.tenant_id AND target.module_slug = locked.module_slug \
                   AND locked.revision = $4 AND locked.active_idempotency_key = $5 \
                   AND locked.claim_owner = '{owner}' \
                   AND locked.active_claimed_at > clock_timestamp() - INTERVAL '{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds'",
                postgres_locked_lifecycle_claim(2, 3),
            ),
            SupportedBackend::Sqlite => "UPDATE module_static_tenant_lifecycle SET revision = {1}, updated_at = {now} \
                WHERE tenant_id = {tenant} AND module_slug = {3} AND revision = {4} AND {claim} AND {live} AND claim_owner = '{owner}'"
                .replace("{owner}", owner)
                .replace("{tenant}", &tenant_key)
                .replace("{claim}", &claim_key)
                .replace("{live}", &lifecycle_claim_live_sql(backend)),
        };
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                render_parameters(&sql, backend),
                values,
            ))
            .await
            .map_err(static_lifecycle_database_error)?;
        if result.rows_affected() == 1 {
            return Ok(next_revision);
        }
        Err(StaticTenantLifecycleStoreError::InconsistentState(
            module_slug.to_string(),
        ))
    }

    /// Clears an aggregate claim after its hook/journal operation reaches a
    /// terminal state. A different command can never clear this claim.
    pub(crate) async fn release<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        idempotency_key: Uuid,
    ) -> Result<(), StaticTenantLifecycleStoreError> {
        Self::release_owned(db, tenant_id, module_slug, idempotency_key, "journal").await
    }

    /// Raw aggregate-release access for integration fixtures only.
    #[cfg(feature = "test-support")]
    pub async fn release_for_test<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        key: Uuid,
    ) -> Result<(), StaticTenantLifecycleStoreError> {
        Self::release(db, tenant_id, module_slug, key).await
    }

    pub(crate) async fn release_settings<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        claim_token: Uuid,
    ) -> Result<(), StaticTenantLifecycleStoreError> {
        Self::release_owned(db, tenant_id, module_slug, claim_token, "settings").await
    }

    async fn release_owned<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
        idempotency_key: Uuid,
        owner: &str,
    ) -> Result<(), StaticTenantLifecycleStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(static_lifecycle_database_error)?;
        let mut values = vec![
            backend.uuid_value(tenant_id),
            module_slug.into(),
            backend.uuid_value(idempotency_key),
        ];
        let tenant_key = static_tenant_key_sql(
            backend,
            1,
            tenant_id,
            &mut values,
            StaticTenantRows::Lifecycle,
        );
        let claim_key = lifecycle_claim_key_sql(backend, 3, idempotency_key, &mut values);
        let sql = "UPDATE module_static_tenant_lifecycle \
            SET active_idempotency_key = NULL, active_claimed_at = NULL, updated_at = {now} \
            WHERE tenant_id = {tenant} AND module_slug = {2} AND {claim} AND claim_owner = '{owner}'"
            .replace("{owner}", owner)
            .replace("{tenant}", &tenant_key)
            .replace("{claim}", &claim_key);
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                render_parameters(&sql, backend),
                values,
            ))
            .await
            .map_err(static_lifecycle_database_error)?;
        if result.rows_affected() != 1 {
            return Err(StaticTenantLifecycleStoreError::InconsistentState(
                module_slug.to_string(),
            ));
        }
        Ok(())
    }
}

fn static_lifecycle_snapshot_from_row(
    backend: SupportedBackend,
    row: sea_orm::QueryResult,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<StaticTenantLifecycleSnapshot, StaticTenantLifecycleStoreError> {
    let revision: i64 = row
        .try_get("", "revision")
        .map_err(static_lifecycle_database_error)?;
    if revision < 0 {
        return Err(StaticTenantLifecycleStoreError::InconsistentState(
            module_slug.to_string(),
        ));
    }
    Ok(StaticTenantLifecycleSnapshot {
        tenant_id,
        module_slug: module_slug.to_string(),
        revision: u64::try_from(revision).map_err(|_| {
            StaticTenantLifecycleStoreError::InconsistentState(module_slug.to_string())
        })?,
        active_idempotency_key: backend
            .optional_uuid_from_row(&row, "active_idempotency_key")
            .map_err(static_lifecycle_database_error)?,
    })
}

/// The CTE must materialize the locked row before the enclosing UPDATE checks
/// the lease clock. A bare UPDATE may evaluate its predicate before waiting
/// on a row lock that does not itself change the row. Parameter positions are
/// owner-controlled, never user input. The UPDATE remains atomic even when
/// the caller supplied a connection instead of an explicit transaction.
fn postgres_locked_lifecycle_claim(tenant_parameter: usize, slug_parameter: usize) -> String {
    format!(
        "WITH locked_claim AS MATERIALIZED (\
         SELECT tenant_id, module_slug, revision, active_idempotency_key, active_claimed_at, claim_owner \
         FROM module_static_tenant_lifecycle \
         WHERE tenant_id = ${tenant_parameter} AND module_slug = ${slug_parameter} FOR UPDATE)"
    )
}

/// Complement of the expiry predicate: NULL or malformed timestamps never
/// authorize a heartbeat or a state revision advance.
fn lifecycle_claim_live_sql(backend: SupportedBackend) -> String {
    match backend {
        SupportedBackend::Postgres => format!(
            "active_claimed_at > clock_timestamp() - INTERVAL '{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds'"
        ),
        SupportedBackend::Sqlite => format!(
            "datetime(active_claimed_at) > datetime('now', '-{STATIC_LIFECYCLE_CLAIM_LEASE_SECONDS} seconds')"
        ),
    }
}

fn static_lifecycle_database_error(
    error: impl std::fmt::Display,
) -> StaticTenantLifecycleStoreError {
    StaticTenantLifecycleStoreError::Database(error.to_string())
}

fn operation_select_sql() -> &'static str {
    "SELECT id, tenant_id, module_slug, requested_enabled, previous_effective_enabled, status, \
     requested_by, trace_id, correlation_id, idempotency_key, expected_revision, recovery_source_id, error_message, created_at, updated_at FROM module_operations"
}

/// Compares only the semantic lifecycle request under the already-matched
/// `(tenant_id, idempotency_key)`. Requester, trace, correlation, and the
/// previously observed effective state are audit/recovery evidence, not
/// replay identity, so a legitimate retry may carry fresh observability
/// context without turning into a conflict.
fn replay_or_conflict(
    request: &ModuleOperationRequest,
    existing: ModuleOperationSnapshot,
) -> Result<ModuleOperationRecordOutcome, ModuleOperationStoreError> {
    validate_replay_command(request, &existing)?;
    Ok(ModuleOperationRecordOutcome::Replayed(
        ModuleOperationRecord { id: existing.id },
    ))
}

/// A replay belongs to the authenticated actor as well as the semantic
/// command. Trace/correlation and the previously derived effective state may
/// change; none of those is the authority for retrieving a prior receipt.
fn validate_replay_command(
    request: &ModuleOperationRequest,
    existing: &ModuleOperationSnapshot,
) -> Result<(), ModuleOperationStoreError> {
    if existing.tenant_id != request.tenant_id
        || existing.module_slug != request.module_slug
        || existing.requested_enabled != request.requested_enabled
        || existing.expected_revision != request.expected_revision
        || existing.recovery_source_id != request.recovery_source_id
        || existing.requested_by != request.requested_by
    {
        return Err(ModuleOperationStoreError::IdempotencyConflict);
    }
    Ok(())
}

fn operation_snapshot(
    backend: SupportedBackend,
    row: sea_orm::QueryResult,
) -> Result<ModuleOperationSnapshot, ModuleOperationStoreError> {
    let status: String = row.try_get("", "status").map_err(database_error)?;
    Ok(ModuleOperationSnapshot {
        id: backend.uuid_from_row(&row, "id").map_err(database_error)?,
        tenant_id: backend
            .uuid_from_row(&row, "tenant_id")
            .map_err(database_error)?,
        module_slug: row.try_get("", "module_slug").map_err(database_error)?,
        requested_enabled: row
            .try_get("", "requested_enabled")
            .map_err(database_error)?,
        previous_effective_enabled: row
            .try_get("", "previous_effective_enabled")
            .map_err(database_error)?,
        status: ModuleOperationStatus::parse(&status).ok_or_else(|| {
            ModuleOperationStoreError::Database(format!(
                "unknown module operation status `{status}`"
            ))
        })?,
        requested_by: row.try_get("", "requested_by").map_err(database_error)?,
        trace_id: row.try_get("", "trace_id").map_err(database_error)?,
        correlation_id: row.try_get("", "correlation_id").map_err(database_error)?,
        idempotency_key: backend
            .optional_uuid_from_row(&row, "idempotency_key")
            .map_err(database_error)?,
        recovery_source_id: row
            .try_get::<Option<String>>("", "recovery_source_id")
            .map_err(database_error)?
            .map(|value| Uuid::parse_str(&value).map_err(database_error))
            .transpose()?,
        expected_revision: row
            .try_get::<Option<i64>>("", "expected_revision")
            .map_err(database_error)?
            .map(|value| {
                u64::try_from(value).map_err(|_| {
                    ModuleOperationStoreError::Database(
                        "module operation has an invalid expected revision".to_string(),
                    )
                })
            })
            .transpose()?,
        error_message: row.try_get("", "error_message").map_err(database_error)?,
        created_at: row.try_get("", "created_at").map_err(database_error)?,
        updated_at: row.try_get("", "updated_at").map_err(database_error)?,
    })
}

fn database_error(error: impl std::fmt::Display) -> ModuleOperationStoreError {
    ModuleOperationStoreError::Database(error.to_string())
}

fn validate_sqlite_journal_identity(
    row: &sea_orm::QueryResult,
) -> Result<bool, ModuleOperationStoreError> {
    let parent_count: i64 = row.try_get("", "parent_count").map_err(database_error)?;
    let orphaned: bool = row
        .try_get("", "orphaned_identity")
        .map_err(database_error)?;
    let matched = crate::backend::sqlite_tenant_module_identity(row)
        .map_err(|_| ModuleOperationStoreError::UnverifiableSqliteIdentity)?;
    if parent_count != 1 || orphaned {
        return Err(ModuleOperationStoreError::UnverifiableSqliteIdentity);
    }
    Ok(matched)
}

async fn validate_sqlite_journal_tenant<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
) -> Result<(), ModuleOperationStoreError> {
    let tenant_keys = crate::backend::sqlite_uuid_keys("?2", "?1");
    let row = db.query_one_raw(Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        format!("SELECT COUNT(*) AS parent_count, NULL AS matched_module, NULL AS matches_parent, \
         (EXISTS(SELECT 1 FROM module_operations WHERE tenant_id COLLATE NOCASE = ?1) AND EXISTS(SELECT 1 FROM module_operations WHERE tenant_id COLLATE NOCASE = ?2)) AS mixed_identity, \
         EXISTS(SELECT 1 FROM module_operations orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity \
         FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})"),
        vec![tenant_id.into(), tenant_id.to_string().into()],
    )).await.map_err(database_error)?.ok_or_else(|| database_error("tenant identity query returned no aggregate"))?;
    validate_sqlite_journal_identity(&row)?;
    Ok(())
}

impl TenantModuleStateStore {
    pub async fn read<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<TenantModuleStateRecord>, ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let tenant_keys = crate::backend::sqlite_uuid_keys("?1", "?3");
        let sql = match backend {
            SupportedBackend::Postgres => {
                "SELECT id, enabled FROM tenant_modules WHERE tenant_id = $1 AND module_slug = $2 LIMIT 1".to_string()
            }
            SupportedBackend::Sqlite => {
                format!("WITH identity AS (SELECT COUNT(*) AS parent_count FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})) \
                 SELECT t.module_slug AS matched_module, t.id, t.enabled, identity.parent_count, \
                 (t.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1)) AS matches_parent, \
                 (EXISTS(SELECT 1 FROM tenant_modules WHERE tenant_id COLLATE NOCASE = ?1) AND \
                  EXISTS(SELECT 1 FROM tenant_modules WHERE tenant_id COLLATE NOCASE = ?3)) AS mixed_identity, \
                 EXISTS(SELECT 1 FROM tenant_modules orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) AND \
                  NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)) AS orphaned_identity \
                 FROM identity LEFT JOIN tenant_modules t ON t.tenant_id COLLATE NOCASE IN ({tenant_keys}) \
                 AND t.module_slug = ?2 LIMIT 2")
            }
        };
        let mut values = vec![backend.uuid_value(tenant_id), module_slug.into()];
        if matches!(backend, SupportedBackend::Sqlite) {
            values.push(tenant_id.into());
        }
        let mut rows = db
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(database_error)?;
        if rows.len() > 1 {
            return Err(database_error(
                "tenant module state has conflicting UUID representations",
            ));
        }
        let Some(row) = rows.pop() else {
            return Ok(None);
        };
        if matches!(backend, SupportedBackend::Sqlite) {
            let orphaned: bool = row
                .try_get("", "orphaned_identity")
                .map_err(database_error)?;
            let matched =
                crate::backend::sqlite_tenant_module_identity(&row).map_err(database_error)?;
            if orphaned {
                return Err(database_error(
                    "tenant module state has an orphaned tenant identity",
                ));
            }
            if !matched {
                return Ok(None);
            }
        }
        let enabled: Option<bool> = row.try_get("", "enabled").map_err(database_error)?;
        Ok(Some(TenantModuleStateRecord {
            id: backend.uuid_from_row(&row, "id").map_err(database_error)?,
            enabled,
            previous_enabled: enabled,
            changed: false,
        }))
    }

    pub(crate) async fn persist_allowed(
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        slug: &str,
        allowed: bool,
    ) -> Result<(), ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let mut values = vec![
            rustok_core::generate_id().into(),
            backend.uuid_value(tenant_id),
            slug.into(),
            allowed.into(),
            json_value(serde_json::json!({})),
        ];
        let tenant = static_tenant_key_sql(
            backend,
            2,
            tenant_id,
            &mut values,
            StaticTenantRows::Overrides,
        );
        let insert = match backend {
            SupportedBackend::Postgres => "VALUES ({1}, {2}, {3}, {4}, {5})".to_string(),
            SupportedBackend::Sqlite => {
                format!("SELECT {{1}}, {tenant}, {{3}}, {{4}}, {{5}} WHERE {tenant} IS NOT NULL")
            }
        };
        execute_one(
            db,
            &format!(
                "INSERT INTO tenant_modules (id, tenant_id, module_slug, allowed, settings) {insert}
                 ON CONFLICT (tenant_id, module_slug) DO UPDATE
                 SET allowed = excluded.allowed, updated_at = {{now}}"
            ),
            values,
        )
        .await
    }

    // Mutations are reserved for the lifecycle owner, which acquires the
    // journal/transition fences and commits the associated operation evidence.
    pub(crate) async fn persist<C: ConnectionTrait>(
        db: &C,
        request: TenantModuleStateRequest,
    ) -> Result<TenantModuleStateRecord, ModuleOperationStoreError> {
        if let Some(state) = Self::read(db, request.tenant_id, &request.module_slug).await? {
            if state.enabled != Some(request.enabled) {
                Self::update_existing(
                    db,
                    request.tenant_id,
                    &request.module_slug,
                    &state,
                    OverrideUpdate::Enabled(Some(request.enabled)),
                )
                .await?;
            }
            return Ok(TenantModuleStateRecord {
                id: state.id,
                enabled: Some(request.enabled),
                previous_enabled: state.enabled,
                changed: state.enabled != Some(request.enabled),
            });
        }

        let id = rustok_core::generate_id();
        Self::insert(
            db,
            id,
            request.tenant_id,
            &request.module_slug,
            Some(request.enabled),
            serde_json::json!({}),
            None,
        )
        .await?;
        Ok(TenantModuleStateRecord {
            id,
            enabled: Some(request.enabled),
            // The row was just created: there is no predecessor state.
            previous_enabled: None,
            changed: true,
        })
    }

    /// Persists tenant module settings without creating or changing
    /// enablement intent.
    ///
    /// An existing row keeps its recorded intent untouched (the column is
    /// not part of the UPDATE). A newly created row stores NULL intent —
    /// "settings without intent" — so the platform default keeps applying
    /// until the tenant explicitly toggles the module; freezing a default
    /// (or, worse, derived effective availability such as a transient
    /// denial) into the column would fabricate tenant intent that outlives
    /// the condition that produced it (audit M-5).
    pub(crate) async fn persist_settings<C: ConnectionTrait>(
        db: &C,
        request: TenantModuleSettingsRequest,
        schema_digest: Option<&str>,
    ) -> Result<TenantModuleSettingsRecord, ModuleOperationStoreError> {
        let module_slug = request.module_slug.clone();
        let settings = request.settings.clone();
        if let Some(state) = Self::read(db, request.tenant_id, &request.module_slug).await? {
            // A settings save never changes recorded enablement intent:
            // the column is not part of this UPDATE at all.
            Self::update_existing(
                db,
                request.tenant_id,
                &request.module_slug,
                &state,
                OverrideUpdate::Settings(request.settings, schema_digest),
            )
            .await?;
            return Ok(TenantModuleSettingsRecord {
                id: state.id,
                module_slug,
                enabled: state.enabled,
                settings,
            });
        }

        let id = rustok_core::generate_id();
        // A first row created by a settings save records no enablement
        // intent (NULL): the platform default keeps applying until the
        // tenant explicitly toggles the module.
        Self::insert(
            db,
            id,
            request.tenant_id,
            &request.module_slug,
            None,
            request.settings,
            schema_digest,
        )
        .await?;
        Ok(TenantModuleSettingsRecord {
            id,
            module_slug,
            enabled: None,
            settings,
        })
    }

    pub(crate) async fn clear<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<(), ModuleOperationStoreError> {
        let Some(state) = Self::read(db, tenant_id, module_slug).await? else {
            return Ok(());
        };
        if state.enabled.is_some() {
            Self::update_existing(
                db,
                tenant_id,
                module_slug,
                &state,
                OverrideUpdate::Enabled(None),
            )
            .await?;
        }
        Ok(())
    }

    async fn insert<C: ConnectionTrait>(
        db: &C,
        id: Uuid,
        tenant_id: Uuid,
        slug: &str,
        enabled: Option<bool>,
        settings: serde_json::Value,
        schema_digest: Option<&str>,
    ) -> Result<(), ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let mut values = vec![
            id.into(),
            backend.uuid_value(tenant_id),
            slug.into(),
            enabled.into(),
            json_value(settings),
        ];
        let (digest_column, digest_parameter) = if let Some(digest) = schema_digest {
            values.push(digest.into());
            (", settings_schema_digest", ", {6}")
        } else {
            ("", "")
        };
        let tenant_key = static_tenant_key_sql(
            backend,
            2,
            tenant_id,
            &mut values,
            StaticTenantRows::Overrides,
        );
        let insert = match backend {
            SupportedBackend::Postgres => {
                format!("VALUES ({{1}}, {{2}}, {{3}}, {{4}}, {{5}}{digest_parameter})")
            }
            SupportedBackend::Sqlite => format!(
                "SELECT {{1}}, {tenant_key}, {{3}}, {{4}}, {{5}}{digest_parameter} WHERE {tenant_key} IS NOT NULL"
            ),
        };
        let sql = format!(
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings{digest_column}) {insert}"
        );
        execute_one(db, &sql, values).await
    }

    async fn update_existing<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        slug: &str,
        state: &TenantModuleStateRecord,
        update: OverrideUpdate<'_>,
    ) -> Result<(), ModuleOperationStoreError> {
        let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
        let (assignment, value, digest) = match update {
            OverrideUpdate::Enabled(value) => ("enabled = {1}", value.into(), None),
            OverrideUpdate::Settings(value, digest) => (
                "settings = {1}, settings_schema_digest = {6}",
                json_value(value),
                Some(sea_orm::Value::from(digest)),
            ),
        };
        let mut values = vec![
            value,
            backend.uuid_value(tenant_id),
            slug.into(),
            state.enabled.into(),
            state.id.into(),
        ];
        values.extend(digest);
        let tenant_key = static_tenant_key_sql(
            backend,
            2,
            tenant_id,
            &mut values,
            StaticTenantRows::Overrides,
        );
        let id_match = static_override_id_sql(backend, 5, state.id, &mut values);
        let enabled_match = match backend {
            SupportedBackend::Postgres => "enabled IS NOT DISTINCT FROM {4}",
            SupportedBackend::Sqlite => "enabled IS {4}",
        };
        let sql = format!(
            "UPDATE tenant_modules SET {assignment}, updated_at = {{now}} \
            WHERE tenant_id = {tenant_key} AND module_slug = {{3}} AND {enabled_match} AND {id_match}"
        );
        execute_one(db, &sql, values).await
    }
}

enum OverrideUpdate<'a> {
    Enabled(Option<bool>),
    Settings(serde_json::Value, Option<&'a str>),
}

fn json_value(value: serde_json::Value) -> sea_orm::Value {
    sea_orm::Value::Json(Some(Box::new(value)))
}

#[derive(Clone, Copy)]
enum StaticTenantRows {
    Lifecycle,
    Overrides,
}

/// Resolve the tenant key inside the mutating statement's SQLite snapshot.
/// The text form is already bound at `position`; the native form is appended.
/// A missing, ambiguous, or orphaned identity produces no writable key.
fn static_tenant_key_sql(
    backend: SupportedBackend,
    position: usize,
    tenant_id: Uuid,
    values: &mut Vec<sea_orm::Value>,
    rows: StaticTenantRows,
) -> String {
    let text = backend.placeholder(position);
    if backend == SupportedBackend::Postgres {
        return text;
    }
    values.push(tenant_id.into());
    let native = backend.placeholder(values.len());
    let table = match rows {
        StaticTenantRows::Lifecycle => "module_static_tenant_lifecycle",
        StaticTenantRows::Overrides => "tenant_modules",
    };
    let keys = crate::backend::sqlite_uuid_keys(&text, &native);
    format!(
        "(SELECT parent.id FROM tenant_identity_keys parent WHERE parent.id COLLATE NOCASE IN ({keys}) \
         AND (SELECT COUNT(*) FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({keys})) = 1 \
         AND NOT EXISTS (SELECT 1 FROM {table} existing \
         WHERE existing.tenant_id COLLATE NOCASE IN ({keys}) AND existing.tenant_id != parent.id))"
    )
}

/// Compare legacy native and current text encodings of an aggregate claim key.
fn lifecycle_claim_key_sql(
    backend: SupportedBackend,
    position: usize,
    key: Uuid,
    values: &mut Vec<sea_orm::Value>,
) -> String {
    let text = backend.placeholder(position);
    if backend == SupportedBackend::Postgres {
        return format!("active_idempotency_key = {text}");
    }
    values.push(key.into());
    let keys = crate::backend::sqlite_uuid_keys(&text, &backend.placeholder(values.len()));
    format!("active_idempotency_key COLLATE NOCASE IN ({keys})")
}

/// Restrict the CAS update to the same logical override ID even if an old
/// SQLite row stored its UUID as text instead of a native blob.
fn static_override_id_sql(
    backend: SupportedBackend,
    position: usize,
    id: Uuid,
    values: &mut Vec<sea_orm::Value>,
) -> String {
    let native = backend.placeholder(position);
    if backend == SupportedBackend::Postgres {
        return format!("id = {native}");
    }
    values.push(id.to_string().into());
    let keys = crate::backend::sqlite_uuid_keys(&backend.placeholder(values.len()), &native);
    format!("id COLLATE NOCASE IN ({keys})")
}

/// Executes a statement that must affect exactly one row.
///
/// The tenant-module writes select the target row first and then update it
/// by id; silently accepting zero affected rows would report a persisted
/// record for a row that no longer exists (concurrently purged), so the
/// affected-row count is part of the success contract.
async fn execute_one<C: ConnectionTrait>(
    db: &C,
    sql_template: &str,
    values: Vec<sea_orm::Value>,
) -> Result<(), ModuleOperationStoreError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(database_error)?;
    let affected = db
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            render_parameters(sql_template, backend),
            values,
        ))
        .await
        .map_err(|error| ModuleOperationStoreError::Database(error.to_string()))?
        .rows_affected();
    if affected != 1 {
        return Err(ModuleOperationStoreError::Database(format!(
            "expected statement to affect exactly one row, affected {affected}"
        )));
    }
    Ok(())
}

/// Validate the SQLite operation and its owner identity in the statement that
/// reads or changes it. A separate preflight can race tenant or journal writes.
/// This matches the supported native operation/key and tenant representations
/// of `find`, and requires a well-formed native idempotency key. It does not
/// establish caller authorization: these APIs still accept an operation ID.
fn sqlite_journal_identity_guard(
    backend: SupportedBackend,
    native_parameter: usize,
    operation_id: Uuid,
    values: &mut Vec<sea_orm::Value>,
) -> String {
    if backend != SupportedBackend::Sqlite {
        return String::new();
    }
    values.push(operation_id.to_string().into());
    let native = format!("?{native_parameter}");
    let text = format!("?{}", values.len());
    let operation_keys = crate::backend::sqlite_uuid_keys(&text, &native);
    let tenant_keys =
        crate::backend::sqlite_uuid_keys("candidate.tenant_canonical", "candidate.tenant_native");
    format!(
        " AND (SELECT COUNT(*) FROM module_operations AS identity_candidate WHERE identity_candidate.id COLLATE NOCASE IN ({operation_keys})) = 1 \
         AND EXISTS (WITH decoded AS (SELECT id, tenant_id, module_slug, idempotency_key, CASE \
             WHEN typeof(tenant_id) = 'blob' AND length(tenant_id) = 16 THEN tenant_id \
             WHEN typeof(tenant_id) = 'text' THEN unhex(replace(replace(replace(replace(lower(tenant_id), 'urn:uuid:', ''), '{{', ''), '}}', ''), '-', '')) \
             ELSE NULL END AS tenant_native FROM module_operations WHERE id = {native}), \
           candidate AS (SELECT decoded.*, lower(substr(hex(tenant_native), 1, 8) || '-' || substr(hex(tenant_native), 9, 4) || '-' || \
             substr(hex(tenant_native), 13, 4) || '-' || substr(hex(tenant_native), 17, 4) || '-' || substr(hex(tenant_native), 21, 12)) AS tenant_canonical FROM decoded) \
           SELECT 1 FROM candidate WHERE typeof(candidate.id) = 'blob' AND length(candidate.id) = 16 \
             AND candidate.module_slug IS NOT NULL \
             AND (candidate.idempotency_key IS NULL OR (typeof(candidate.idempotency_key) = 'blob' AND length(candidate.idempotency_key) = 16)) \
             AND typeof(candidate.tenant_native) = 'blob' AND length(candidate.tenant_native) = 16 \
             AND candidate.tenant_id COLLATE NOCASE IN ({tenant_keys}) \
             AND (SELECT COUNT(*) FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys})) = 1 \
             AND candidate.tenant_id = (SELECT id FROM tenant_identity_keys WHERE id COLLATE NOCASE IN ({tenant_keys}) LIMIT 1) \
             AND NOT (EXISTS(SELECT 1 FROM module_operations WHERE tenant_id = candidate.tenant_native) AND \
                      EXISTS(SELECT 1 FROM module_operations WHERE typeof(tenant_id) = 'text' AND tenant_id COLLATE NOCASE IN ({tenant_keys}))) \
             AND NOT EXISTS(SELECT 1 FROM module_operations orphan WHERE orphan.tenant_id COLLATE NOCASE IN ({tenant_keys}) \
                      AND NOT EXISTS(SELECT 1 FROM tenant_identity_keys parent WHERE parent.id = orphan.tenant_id)))"
    )
}

fn render_parameters(sql_template: &str, backend: SupportedBackend) -> String {
    let mut rendered = String::with_capacity(sql_template.len());
    let mut remaining = sql_template;
    while let Some(start) = remaining.find('{') {
        rendered.push_str(&remaining[..start]);
        remaining = &remaining[start..];
        let Some(end) = remaining.find('}') else {
            rendered.push_str(remaining);
            return rendered;
        };
        let key = &remaining[1..end];
        if key == "now" {
            rendered.push_str(backend.now_sql());
        } else if !key.is_empty()
            && key.bytes().all(|byte| byte.is_ascii_digit())
            && let Ok(index) = key.parse::<usize>()
            && index > 0
        {
            rendered.push_str(&backend.placeholder(index));
        } else {
            rendered.push_str(&remaining[..=end]);
        }
        remaining = &remaining[end + 1..];
    }
    rendered.push_str(remaining);
    rendered
}

#[cfg(test)]
mod tests {
    use rustok_api::StaticModuleSettingsReader;
    use sea_orm::{Database, DbBackend, Statement};
    use serde_json::json;

    use super::*;

    #[test]
    fn sql_parameter_rendering_supports_all_positions_without_touching_literals() {
        let template = "VALUES ({1}, {10}, {12}, {123}, '{}', {now})";
        for (backend, prefix) in [
            (SupportedBackend::Sqlite, "?"),
            (SupportedBackend::Postgres, "$"),
        ] {
            let expected = format!(
                "VALUES ({prefix}1, {prefix}10, {prefix}12, {prefix}123, '{{}}', {})",
                backend.now_sql()
            );
            assert_eq!(render_parameters(template, backend), expected);
        }
    }

    async fn database() -> sea_orm::DatabaseConnection {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        database
            .execute_unprepared("CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants")
            .await
            .expect("tenant table");
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, \
                    id TEXT PRIMARY KEY NOT NULL, \
                    tenant_id TEXT NOT NULL, \
                    module_slug TEXT NOT NULL, \
                    enabled BOOLEAN NULL, \
                    settings JSON NOT NULL, \
                    settings_schema_digest TEXT, \
                    updated_at TEXT\
                 )"
                .to_string(),
            ))
            .await
            .expect("tenant modules table");
        database
            .execute_unprepared(
                "CREATE TRIGGER fixture_tenant AFTER INSERT ON tenant_modules BEGIN \
                 INSERT OR IGNORE INTO tenants (id) VALUES (NEW.tenant_id); END",
            )
            .await
            .expect("tenant fixture trigger");
        database
    }

    #[tokio::test]
    async fn override_writes_preserve_parent_identity_and_detect_stale_rows() {
        let mut options = sea_orm::ConnectOptions::new("sqlite::memory:");
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        let db = Database::connect(options).await.unwrap();
        for sql in [
            "PRAGMA foreign_keys = ON",
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants",
            "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, id BLOB PRIMARY KEY NOT NULL, tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL, \
             enabled BOOLEAN, settings TEXT NOT NULL, settings_schema_digest TEXT, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
             updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, UNIQUE (tenant_id, module_slug), FOREIGN KEY (tenant_id) REFERENCES tenants(id))",
        ] {
            db.execute_unprepared(sql).await.unwrap();
        }
        let native = Uuid::new_v4();
        let text = Uuid::new_v4();
        let uppercase = Uuid::new_v4();
        for parent in [
            native.into(),
            text.to_string().into(),
            uppercase.to_string().to_uppercase().into(),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![parent],
            ))
            .await
            .unwrap();
        }
        for tenant in [native, text, uppercase] {
            let created = TenantModuleStateStore::persist_settings(
                &db,
                TenantModuleSettingsRequest {
                    tenant_id: tenant,
                    module_slug: "blog".into(),
                    settings: json!({"first": true}),
                },
                None,
            )
            .await
            .unwrap();
            assert_eq!(created.enabled, None);
            // Historical override IDs may be stored as text.
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE tenant_modules SET id = ?1 WHERE id = ?2",
                vec![created.id.to_string().into(), created.id.into()],
            ))
            .await
            .unwrap();
            let toggled = TenantModuleStateStore::persist(
                &db,
                TenantModuleStateRequest {
                    tenant_id: tenant,
                    module_slug: "blog".into(),
                    enabled: true,
                },
            )
            .await
            .unwrap();
            assert_eq!(toggled.previous_enabled, None);
            let changed = TenantModuleStateStore::persist_settings(
                &db,
                TenantModuleSettingsRequest {
                    tenant_id: tenant,
                    module_slug: "blog".into(),
                    settings: json!({"second": true}),
                },
                None,
            )
            .await
            .unwrap();
            assert_eq!(changed.id, created.id);
            assert_eq!(changed.enabled, Some(true));
            let stale = TenantModuleStateStore::read(&db, tenant, "blog")
                .await
                .unwrap()
                .unwrap();
            TenantModuleStateStore::clear(&db, tenant, "blog")
                .await
                .unwrap();
            assert!(
                TenantModuleStateStore::update_existing(
                    &db,
                    tenant,
                    "blog",
                    &stale,
                    OverrideUpdate::Enabled(Some(false))
                )
                .await
                .is_err()
            );
            let reader = crate::DatabaseStaticModuleSettingsReader::new(db.clone());
            let after = reader.settings(tenant, "blog").await.unwrap().unwrap();
            assert_eq!(after.enabled, None);
            assert_eq!(after.settings, json!({"second": true}));
        }
        let before_ambiguity = TenantModuleStateStore::read(&db, native, "blog")
            .await
            .unwrap()
            .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?1)",
            vec![native.to_string().to_uppercase().into()],
        ))
        .await
        .unwrap();
        assert!(
            TenantModuleStateStore::update_existing(
                &db,
                native,
                "blog",
                &before_ambiguity,
                OverrideUpdate::Settings(json!({"must_not_persist": true}), None)
            )
            .await
            .is_err()
        );
        assert!(
            TenantModuleStateStore::persist_settings(
                &db,
                TenantModuleSettingsRequest {
                    tenant_id: native,
                    module_slug: "blog".into(),
                    settings: json!({"must_not_persist": true}),
                }
                None,
            )
            .await
            .is_err()
        );
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "DELETE FROM tenants WHERE id = ?1",
            vec![native.to_string().to_uppercase().into()],
        ))
        .await
        .unwrap();
        let reader = crate::DatabaseStaticModuleSettingsReader::new(db.clone());
        assert_eq!(
            reader
                .settings(native, "blog")
                .await
                .unwrap()
                .unwrap()
                .settings,
            json!({"second": true})
        );
    }

    #[tokio::test]
    async fn tenant_state_and_recovery_read_native_uuid_and_reject_ambiguity() {
        let database = database().await;
        let tenant_id = Uuid::new_v4();
        database.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings) VALUES (?1, ?2, 'blog', TRUE, '{}')",
            vec![Uuid::new_v4().to_string().into(), tenant_id.into()],
        )).await.unwrap();
        assert_eq!(
            TenantModuleStateStore::read(&database, tenant_id, "blog")
                .await
                .unwrap()
                .unwrap()
                .enabled,
            Some(true)
        );
        assert_eq!(
            crate::recovery::read_tenant_override_enabled(&database, tenant_id, "blog")
                .await
                .unwrap(),
            Some(true)
        );
        database.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings) VALUES (?1, ?2, 'other', FALSE, '{}')",
            vec![Uuid::new_v4().to_string().into(), tenant_id.to_string().into()],
        )).await.unwrap();
        assert!(
            TenantModuleStateStore::read(&database, tenant_id, "missing")
                .await
                .is_err()
        );
        assert!(
            crate::recovery::read_tenant_override_enabled(&database, tenant_id, "blog")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn settings_persistence_creates_no_intent_and_preserves_recorded_intent() {
        let database = database().await;
        let tenant_id = Uuid::new_v4();
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![tenant_id.to_string().into()],
            ))
            .await
            .unwrap();
        // A first settings save records no enablement intent: the row
        // carries settings only and the platform default keeps applying.
        let dormant = TenantModuleStateStore::persist_settings(
            &database,
            TenantModuleSettingsRequest {
                tenant_id,
                module_slug: "optional_module".to_string(),
                settings: json!({ "value": 1 }),
            },
            None,
        )
        .await
        .expect("settings without intent");
        assert_eq!(dormant.module_slug, "optional_module");
        assert_eq!(dormant.enabled, None);
        assert_eq!(dormant.settings, json!({ "value": 1 }));

        // An explicit toggle records intent on the same row; the previous
        // state reports "no recorded intent", not a fabricated boolean.
        let toggled = TenantModuleStateStore::persist(
            &database,
            TenantModuleStateRequest {
                tenant_id,
                module_slug: "optional_module".to_string(),
                enabled: false,
            },
        )
        .await
        .expect("explicit disable");
        assert_eq!(toggled.id, dormant.id);
        assert_eq!(toggled.enabled, Some(false));
        assert_eq!(toggled.previous_enabled, None);
        assert!(toggled.changed);

        // A later settings save must not disturb the recorded intent.
        let refreshed = TenantModuleStateStore::persist_settings(
            &database,
            TenantModuleSettingsRequest {
                tenant_id,
                module_slug: "optional_module".to_string(),
                settings: json!({ "value": 11 }),
            },
            None,
        )
        .await
        .expect("refreshed settings");
        assert_eq!(refreshed.id, dormant.id);
        assert_eq!(refreshed.enabled, Some(false));
        assert_eq!(refreshed.settings, json!({ "value": 11 }));

        // Re-recording the same intent is not a change.
        let repeated = TenantModuleStateStore::persist(
            &database,
            TenantModuleStateRequest {
                tenant_id,
                module_slug: "optional_module".to_string(),
                enabled: false,
            },
        )
        .await
        .expect("repeated disable");
        assert_eq!(repeated.enabled, Some(false));
        assert_eq!(repeated.previous_enabled, Some(false));
        assert!(!repeated.changed);
    }

    #[tokio::test]
    async fn disable_and_reenable_preserve_settings_for_the_runtime_reader() {
        let database = database().await;
        let tenant_id = Uuid::new_v4();
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![tenant_id.to_string().into()],
            ))
            .await
            .unwrap();
        TenantModuleStateStore::persist_settings(
            &database,
            TenantModuleSettingsRequest {
                tenant_id,
                module_slug: "blog".to_string(),
                settings: json!({ "use_reactions": true }),
            },
            None,
        )
        .await
        .expect("enabled Blog settings");

        TenantModuleStateStore::persist(
            &database,
            TenantModuleStateRequest {
                tenant_id,
                module_slug: "blog".to_string(),
                enabled: false,
            },
        )
        .await
        .expect("disable Blog");

        let reader = crate::DatabaseStaticModuleSettingsReader::new(database.clone());
        let disabled = reader
            .settings(tenant_id, "blog")
            .await
            .expect("disabled settings read")
            .expect("disabled settings row");
        assert_eq!(disabled.enabled, Some(false));
        assert_eq!(disabled.settings, json!({ "use_reactions": true }));

        TenantModuleStateStore::persist(
            &database,
            TenantModuleStateRequest {
                tenant_id,
                module_slug: "blog".to_string(),
                enabled: true,
            },
        )
        .await
        .expect("re-enable Blog");

        let reenabled = reader
            .settings(tenant_id, "blog")
            .await
            .expect("re-enabled settings read")
            .expect("re-enabled settings row");
        assert_eq!(reenabled.enabled, Some(true));
        assert_eq!(reenabled.settings, json!({ "use_reactions": true }));
    }

    async fn operation_database() -> sea_orm::DatabaseConnection {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("operation database");
        create_operation_tables(&database).await;
        database
    }

    async fn create_operation_tables(database: &DatabaseConnection) {
        database.execute_unprepared(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL); CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants",
        ).await.expect("tenant identity fixture");
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "CREATE TABLE module_operations (\
                    id TEXT PRIMARY KEY NOT NULL, \
                    tenant_id TEXT NOT NULL, \
                    module_slug TEXT NOT NULL, \
                    requested_enabled BOOLEAN NOT NULL, \
                    previous_effective_enabled BOOLEAN NOT NULL, \
                    status TEXT NOT NULL, \
                    requested_by TEXT, \
                    trace_id TEXT, \
                    correlation_id TEXT, \
                    idempotency_key TEXT, \
                    recovery_source_id TEXT, \
                    expected_revision INTEGER, \
                    error_message TEXT, \
                    result_snapshot TEXT, \
                    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
                    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP\
                 )"
                .to_string(),
            ))
            .await
            .expect("module operations table");
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "CREATE UNIQUE INDEX uq_module_operations_tenant_idempotency_key \
                 ON module_operations (tenant_id, idempotency_key) \
                 WHERE idempotency_key IS NOT NULL"
                    .to_string(),
            ))
            .await
            .expect("module operations idempotency index");
        database
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "CREATE TABLE module_static_tenant_lifecycle (\
                    tenant_id TEXT NOT NULL, \
                    module_slug TEXT NOT NULL, \
                    revision INTEGER NOT NULL, \
                    active_idempotency_key TEXT, \
                    active_claimed_at TEXT, \
                    claim_owner TEXT NOT NULL DEFAULT 'journal', \
                    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
                    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, \
                    PRIMARY KEY (tenant_id, module_slug)\
                 )"
                .to_string(),
            ))
            .await
            .expect("module lifecycle aggregate table");
        database.execute_unprepared(
            "CREATE TRIGGER fixture_lifecycle_tenant AFTER INSERT ON module_static_tenant_lifecycle BEGIN \
             INSERT OR IGNORE INTO tenants (id) VALUES (NEW.tenant_id); END",
        ).await.expect("lifecycle tenant fixture");
    }

    fn operation_request(
        tenant_id: Uuid,
        module_slug: &str,
        idempotency_key: Uuid,
    ) -> ModuleOperationRequest {
        ModuleOperationRequest {
            tenant_id,
            module_slug: module_slug.to_string(),
            requested_enabled: true,
            previous_effective_enabled: false,
            requested_by: Some("operator".to_string()),
            trace_id: Some("test:operation-store".to_string()),
            correlation_id: Uuid::new_v4().to_string(),
            idempotency_key: Some(idempotency_key),
            recovery_source_id: None,
            expected_revision: Some(0),
        }
    }

    async fn seed_native_tenant(database: &sea_orm::DatabaseConnection, tenant_id: Uuid) {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![tenant_id.into()],
            ))
            .await
            .unwrap();
    }

    async fn raw_journal_status(
        database: &sea_orm::DatabaseConnection,
        operation_id: Uuid,
    ) -> String {
        database
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT status FROM module_operations WHERE id = ?1",
                vec![operation_id.into()],
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "status")
            .unwrap()
    }

    async fn insert_stale_operation(
        database: &sea_orm::DatabaseConnection,
        operation_id: Uuid,
        tenant_id: Uuid,
        module_slug: &str,
        status: ModuleOperationStatus,
        idempotency_key: Uuid,
    ) {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_operations (\
                    id, tenant_id, module_slug, requested_enabled, \
                    previous_effective_enabled, status, requested_by, trace_id, \
                    correlation_id, idempotency_key, expected_revision, \
                    error_message, created_at, updated_at\
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                vec![
                    operation_id.into(),
                    tenant_id.to_string().into(),
                    module_slug.into(),
                    true.into(),
                    false.into(),
                    status.as_str().into(),
                    "operator".into(),
                    "test:stale-operation".into(),
                    Uuid::new_v4().to_string().into(),
                    idempotency_key.into(),
                    0_i64.into(),
                    Option::<String>::None.into(),
                    "2000-01-01T00:00:00.000+00:00".into(),
                    "2000-01-01T00:00:00.000+00:00".into(),
                ],
            ))
            .await
            .expect("stale operation insert");
    }

    async fn insert_claim(
        database: &sea_orm::DatabaseConnection,
        tenant_id: Uuid,
        module_slug: &str,
        revision: i64,
        idempotency_key: Option<Uuid>,
        claimed_at: Option<String>,
    ) {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_static_tenant_lifecycle (\
                    tenant_id, module_slug, revision, active_idempotency_key, \
                    active_claimed_at\
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                vec![
                    tenant_id.to_string().into(),
                    module_slug.into(),
                    revision.into(),
                    idempotency_key.map(|key| key.to_string()).into(),
                    claimed_at.into(),
                ],
            ))
            .await
            .expect("lifecycle claim insert");
    }

    #[tokio::test]
    async fn reaper_rejects_orphaned_or_ambiguous_journal_tenants_without_mutating_operations() {
        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        seed_native_tenant(&database, tenant_id).await;
        let operation_id = Uuid::new_v4();
        insert_stale_operation(
            &database,
            operation_id,
            tenant_id,
            "orphan",
            ModuleOperationStatus::Running,
            Uuid::new_v4(),
        )
        .await;
        let healthy_tenant = Uuid::new_v4();
        let healthy_operation = Uuid::new_v4();
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![healthy_tenant.to_string().into()],
            ))
            .await
            .unwrap();
        insert_stale_operation(
            &database,
            healthy_operation,
            healthy_tenant,
            "healthy",
            ModuleOperationStatus::Running,
            Uuid::new_v4(),
        )
        .await;
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET updated_at = '1999-01-01T00:00:00Z' WHERE id = ?1",
                vec![healthy_operation.into()],
            ))
            .await
            .unwrap();
        assert!(matches!(
            ModuleOperationJournal::reap_stale(&database, 10).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(
            ModuleOperationJournal::find(&database, healthy_operation)
                .await
                .unwrap()
                .unwrap()
                .status,
            ModuleOperationStatus::Running,
            "the earlier candidate's status update must roll back with the batch"
        );
        assert!(matches!(
            ModuleOperationJournal::find(&database, operation_id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(raw_journal_status(&database, operation_id).await, "running");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![tenant_id.to_string().into()],
            ))
            .await
            .unwrap();
        assert!(matches!(
            ModuleOperationJournal::reap_stale(&database, 10).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert!(matches!(
            ModuleOperationJournal::find(&database, operation_id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(raw_journal_status(&database, operation_id).await, "running");
    }

    // Separate session-local search paths require single-connection pools.
    // A panic can leave an isolated schema behind: use a disposable database.
    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_lifecycle_live_claims_recheck_expiry_after_row_lock_wait() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("test database URL");
        async fn db(url: &str) -> DatabaseConnection {
            let mut options = sea_orm::ConnectOptions::new(url);
            options
                .max_connections(1)
                .min_connections(1)
                .sqlx_logging(false);
            Database::connect(options).await.unwrap()
        }
        let locker = db(&url).await;
        let worker = db(&url).await;
        let monitor = db(&url).await;
        let schema = format!("lifecycle_expiry_test_{}", Uuid::new_v4().simple());
        locker.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema}; \
            CREATE TABLE module_static_tenant_lifecycle (tenant_id UUID NOT NULL, module_slug TEXT NOT NULL, revision BIGINT NOT NULL, active_idempotency_key UUID, active_claimed_at TIMESTAMPTZ, claim_owner TEXT NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), PRIMARY KEY(tenant_id,module_slug)); \
            CREATE TABLE settings_write_probe (value TEXT NOT NULL)")).await.unwrap();
        worker
            .execute_unprepared(&format!("SET search_path TO {schema}"))
            .await
            .unwrap();
        let pid: i32 = worker
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        let tenant = Uuid::new_v4();
        let key = Uuid::new_v4();

        // First verify that the new statements still permit live claims and
        // fence a wrong owner, revision, or key (not just expired work).
        locker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO module_static_tenant_lifecycle (tenant_id,module_slug,revision,active_idempotency_key,active_claimed_at,claim_owner) VALUES ($1,'live',0,$2,clock_timestamp(),'journal')",
            vec![tenant.into(), key.into()])).await.unwrap();
        assert!(
            !StaticTenantLifecycleStore::heartbeat(&worker, tenant, "live", 0, Uuid::new_v4())
                .await
                .unwrap()
        );
        assert!(
            !StaticTenantLifecycleStore::heartbeat(&worker, tenant, "live", 1, key)
                .await
                .unwrap()
        );
        assert!(
            StaticTenantLifecycleStore::heartbeat(&worker, tenant, "live", 0, key)
                .await
                .unwrap()
        );
        assert!(
            StaticTenantLifecycleStore::advance_settings(&worker, tenant, "live", 0, key)
                .await
                .is_err()
        );
        assert_eq!(
            StaticTenantLifecycleStore::advance(&worker, tenant, "live", 0, key)
                .await
                .unwrap(),
            1
        );

        for (slug, owner, action) in [
            ("heartbeat", "journal", 0_u8),
            ("advance", "journal", 1),
            ("settings", "settings", 2),
        ] {
            locker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "INSERT INTO module_static_tenant_lifecycle (tenant_id,module_slug,revision,active_idempotency_key,active_claimed_at,claim_owner) VALUES ($1,$2,0,$3,clock_timestamp()-interval '298 seconds',$4)",
                vec![tenant.into(), slug.into(), key.into(), owner.into()])).await.unwrap();
            let tx = locker.begin().await.unwrap();
            tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT tenant_id FROM module_static_tenant_lifecycle WHERE tenant_id=$1 AND module_slug=$2 FOR UPDATE",
                vec![tenant.into(), slug.into()])).await.unwrap();
            let worker = worker.clone();
            let task = tokio::spawn(async move {
                match action {
                    0 => StaticTenantLifecycleStore::heartbeat(&worker, tenant, slug, 0, key)
                        .await
                        .unwrap(),
                    1 => match StaticTenantLifecycleStore::advance(&worker, tenant, slug, 0, key)
                        .await
                    {
                        Ok(_) => true,
                        Err(StaticTenantLifecycleStoreError::InconsistentState(_)) => false,
                        Err(error) => panic!("unexpected journal advance error: {error}"),
                    },
                    2 => {
                        let settings_tx = worker.begin().await.unwrap();
                        settings_tx
                            .execute_unprepared(
                                "INSERT INTO settings_write_probe VALUES ('uncommitted')",
                            )
                            .await
                            .unwrap();
                        match StaticTenantLifecycleStore::advance_settings(
                            &settings_tx,
                            tenant,
                            slug,
                            0,
                            key,
                        )
                        .await
                        {
                            Ok(_) => {
                                settings_tx.commit().await.unwrap();
                                true
                            }
                            Err(StaticTenantLifecycleStoreError::InconsistentState(_)) => {
                                settings_tx.rollback().await.unwrap();
                                false
                            }
                            Err(error) => {
                                settings_tx.rollback().await.unwrap();
                                panic!("unexpected settings advance error: {error}")
                            }
                        }
                    }
                    _ => unreachable!(),
                }
            });
            let mut blocked = false;
            for _ in 0..100 {
                let row = monitor.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                    "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock') AS blocked", vec![pid.into()])).await.unwrap().unwrap();
                if row.try_get::<bool>("", "blocked").unwrap() {
                    blocked = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(blocked, "{slug} did not wait for the row lock");
            tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
            tx.commit().await.unwrap();
            assert!(
                !task.await.unwrap(),
                "{slug} must reject a claim that expired during the wait"
            );
            let row = locker.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT revision, active_claimed_at > clock_timestamp()-interval '300 seconds' AS live FROM module_static_tenant_lifecycle WHERE tenant_id=$1 AND module_slug=$2",
                vec![tenant.into(), slug.into()])).await.unwrap().unwrap();
            assert_eq!(row.try_get::<i64>("", "revision").unwrap(), 0);
            assert!(!row.try_get::<bool>("", "live").unwrap());
        }
        let probe = locker
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS count FROM settings_write_probe",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            probe.try_get::<i64>("", "count").unwrap(),
            0,
            "state write must roll back with lost settings claim"
        );
        locker
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    // Tests SKIP LOCKED and wraparound using independent single-connection
    // pools. A panic may leave the isolated schema in the disposable database.
    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_reaper_cursor_revisits_skipped_locked_row_after_wrap() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("test database URL");
        async fn db(url: &str) -> DatabaseConnection {
            let mut options = sea_orm::ConnectOptions::new(url);
            options
                .max_connections(1)
                .min_connections(1)
                .sqlx_logging(false);
            Database::connect(options).await.unwrap()
        }
        let locker = db(&url).await;
        let worker = db(&url).await;
        let schema = format!("reaper_page_test_{}", Uuid::new_v4().simple());
        locker.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema}; \
            CREATE TABLE module_operations (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, module_slug TEXT NOT NULL, requested_enabled BOOLEAN NOT NULL, previous_effective_enabled BOOLEAN NOT NULL, status TEXT NOT NULL, requested_by TEXT, trace_id TEXT, correlation_id TEXT, idempotency_key UUID, recovery_source_id TEXT, expected_revision BIGINT, error_message TEXT, created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL); \
            CREATE TABLE module_static_tenant_lifecycle (tenant_id UUID NOT NULL, module_slug TEXT NOT NULL, revision BIGINT NOT NULL, active_idempotency_key UUID, active_claimed_at TIMESTAMPTZ, claim_owner TEXT NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(), PRIMARY KEY (tenant_id,module_slug))")).await.unwrap();
        worker
            .execute_unprepared(&format!("SET search_path TO {schema}"))
            .await
            .unwrap();
        let tenant = Uuid::new_v4();
        let orphan_id = Uuid::from_u128(1);
        let live_id = Uuid::from_u128(2);
        let live_key = Uuid::new_v4();
        for (id, slug, key) in [
            (orphan_id, "orphan", Uuid::new_v4()),
            (live_id, "live", live_key),
        ] {
            locker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "INSERT INTO module_operations (id,tenant_id,module_slug,requested_enabled,previous_effective_enabled,status,idempotency_key,created_at,updated_at) VALUES ($1,$2,$3,true,false,'running',$4,clock_timestamp()-interval '1 day',clock_timestamp()-interval '1 day')",
                vec![id.into(), tenant.into(), slug.into(), key.into()])).await.unwrap();
        }
        locker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO module_static_tenant_lifecycle (tenant_id,module_slug,revision,active_idempotency_key,active_claimed_at,claim_owner) VALUES ($1,'live',0,$2,clock_timestamp(),'journal')",
            vec![tenant.into(), live_key.into()])).await.unwrap();
        let lock = locker.begin().await.unwrap();
        lock.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM module_operations WHERE id=$1 FOR UPDATE",
            vec![orphan_id.into()],
        ))
        .await
        .unwrap();
        let (first, cursor) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            ModuleOperationJournal::reap_stale_page(&worker, 1, None),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(first.scanned, 1);
        assert!(!first.has_changes());
        let (end, cursor) = ModuleOperationJournal::reap_stale_page(&worker, 1, cursor.as_ref())
            .await
            .unwrap();
        assert_eq!(end.scanned, 0);
        assert!(cursor.is_none());
        lock.commit().await.unwrap();
        let (wrapped, _) = ModuleOperationJournal::reap_stale_page(&worker, 1, cursor.as_ref())
            .await
            .unwrap();
        assert_eq!(wrapped.orphaned, 1);
        let row = locker
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT status FROM module_operations WHERE id=$1",
                vec![orphan_id.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<String>("", "status").unwrap(), "orphaned");
        locker
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn reaper_never_releases_settings_claim_even_with_same_key() {
        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        let operation_id = Uuid::new_v4();
        let key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            operation_id,
            tenant_id,
            "settings-owner",
            ModuleOperationStatus::Running,
            key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "settings-owner",
            0,
            Some(key),
            Some("2000-01-01T00:00:00Z".into()),
        )
        .await;
        database
            .execute_unprepared(
                "UPDATE module_static_tenant_lifecycle SET claim_owner = 'settings'",
            )
            .await
            .unwrap();
        let report = ModuleOperationJournal::reap_stale(&database, 10)
            .await
            .unwrap();
        assert_eq!(report.orphaned, 1);
        assert_eq!(report.released_claims, 0);
        assert_eq!(
            StaticTenantLifecycleStore::snapshot(&database, tenant_id, "settings-owner")
                .await
                .unwrap()
                .active_idempotency_key,
            Some(key)
        );
    }

    #[tokio::test]
    async fn reaper_eventually_reaches_orphan_behind_live_batch() {
        let database = operation_database().await;
        let tenant = Uuid::new_v4();
        let live_id = Uuid::from_u128(1);
        let live_key = Uuid::new_v4();
        let orphan_id = Uuid::from_u128(2);
        insert_stale_operation(
            &database,
            live_id,
            tenant,
            "live",
            ModuleOperationStatus::Running,
            live_key,
        )
        .await;
        insert_stale_operation(
            &database,
            orphan_id,
            tenant,
            "orphan",
            ModuleOperationStatus::Running,
            Uuid::new_v4(),
        )
        .await;
        insert_claim(
            &database,
            tenant,
            "live",
            0,
            Some(live_key),
            Some(Utc::now().to_rfc3339()),
        )
        .await;
        database.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_operations SET updated_at = '1999-01-01T00:00:00.000+00:00' WHERE id = ?1",
            vec![live_id.into()],
        )).await.unwrap();
        let mut cursor = None;
        for _ in 0..3 {
            let (_, next) = ModuleOperationJournal::reap_stale_page(&database, 1, cursor.as_ref())
                .await
                .unwrap();
            cursor = next;
        }
        assert_eq!(raw_journal_status(&database, live_id).await, "running");
        assert_eq!(raw_journal_status(&database, orphan_id).await, "orphaned");
    }

    #[tokio::test]
    async fn reaper_ignores_terminal_history_without_releasing_its_claims() {
        let database = operation_database().await;
        let tenant = Uuid::new_v4();
        let historical = [
            (Uuid::from_u128(1), ModuleOperationStatus::Failed),
            (Uuid::from_u128(2), ModuleOperationStatus::Committed),
            (
                Uuid::from_u128(3),
                ModuleOperationStatus::CommittedHookFailed,
            ),
            (Uuid::from_u128(4), ModuleOperationStatus::Orphaned),
        ];
        for (id, status) in historical {
            // History may contain entries without a verifiable tenant.
            // None of these statuses permits automatic mutation or release.
            insert_stale_operation(
                &database,
                id,
                Uuid::new_v4(),
                "historical",
                status,
                Uuid::new_v4(),
            )
            .await;
        }
        let fenced = Uuid::from_u128(5);
        let fenced_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            fenced,
            tenant,
            "fenced",
            ModuleOperationStatus::CommittedHookFailed,
            fenced_key,
        )
        .await;
        insert_claim(
            &database,
            tenant,
            "fenced",
            1,
            Some(fenced_key),
            Some("2000-01-01T00:00:00Z".into()),
        )
        .await;
        let active = Uuid::from_u128(6);
        insert_stale_operation(
            &database,
            active,
            tenant,
            "active",
            ModuleOperationStatus::Running,
            Uuid::new_v4(),
        )
        .await;

        let (page, _) = ModuleOperationJournal::reap_stale_page(&database, 1, None)
            .await
            .expect("terminal history must not block an eligible journal operation");
        assert_eq!(page.scanned, 1);
        assert_eq!(page.orphaned, 1);
        assert_eq!(page.released_claims, 0);
        assert_eq!(raw_journal_status(&database, active).await, "orphaned");
        for (id, status) in historical {
            assert_eq!(raw_journal_status(&database, id).await, status.as_str());
        }
        assert_eq!(
            raw_journal_status(&database, fenced).await,
            "committed_hook_failed"
        );
        assert_eq!(
            StaticTenantLifecycleStore::snapshot(&database, tenant, "fenced")
                .await
                .unwrap()
                .active_idempotency_key,
            Some(fenced_key),
        );
    }

    #[tokio::test]
    async fn reaper_rejects_legacy_sqlite_id_then_continues_after_repair() {
        let database = operation_database().await;
        let tenant = Uuid::new_v4();
        let native_id = Uuid::from_u128(1);
        let text_id = Uuid::from_u128(2);
        let native_claim_key = Uuid::new_v4();
        let text_claim_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            native_id,
            tenant,
            "native",
            ModuleOperationStatus::Running,
            native_claim_key,
        )
        .await;
        insert_stale_operation(
            &database,
            text_id,
            tenant,
            "text",
            ModuleOperationStatus::Running,
            text_claim_key,
        )
        .await;
        for (slug, key) in [("native", native_claim_key), ("text", text_claim_key)] {
            insert_claim(
                &database,
                tenant,
                slug,
                0,
                Some(key),
                Some(Utc::now().to_rfc3339()),
            )
            .await;
        }
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET id = ?1 WHERE id = ?2",
                vec![text_id.to_string().into(), text_id.into()],
            ))
            .await
            .unwrap();

        let (first, first_cursor) = ModuleOperationJournal::reap_stale_page(&database, 1, None)
            .await
            .unwrap();
        assert_eq!(first.scanned, 1);
        assert!(!first.has_changes());
        let first_cursor = first_cursor.expect("full page has continuation");
        assert!(first_cursor.key.starts_with("blob:"));
        assert!(matches!(
            ModuleOperationJournal::reap_stale_page(&database, 1, Some(&first_cursor)).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        // Reconcile the legacy operation ID before retrying the same page.
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET id = ?1 WHERE id = ?2",
                vec![text_id.into(), text_id.to_string().into()],
            ))
            .await
            .unwrap();
        let (second, second_cursor) =
            ModuleOperationJournal::reap_stale_page(&database, 1, Some(&first_cursor))
                .await
                .unwrap();
        assert_eq!(second.scanned, 1);
        assert!(!second.has_changes());
        let second_cursor = second_cursor.expect("full page has continuation");
        assert!(second_cursor.key.starts_with("blob:"));
        let (end, next) =
            ModuleOperationJournal::reap_stale_page(&database, 1, Some(&second_cursor))
                .await
                .unwrap();
        assert_eq!(end.scanned, 0);
        assert!(next.is_none());
        let (wrapped, _) = ModuleOperationJournal::reap_stale_page(&database, 1, next.as_ref())
            .await
            .unwrap();
        assert_eq!(wrapped.scanned, 1);
    }

    #[tokio::test]
    async fn reaper_rejects_cross_tenant_duplicate_operation_uuid_before_mutation() {
        let database = operation_database().await;
        let first_tenant = Uuid::new_v4();
        let second_tenant = Uuid::new_v4();
        let id = Uuid::from_u128(1);
        let temporary_id = Uuid::from_u128(2);
        let first_key = Uuid::new_v4();
        let second_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            id,
            first_tenant,
            "first",
            ModuleOperationStatus::Running,
            first_key,
        )
        .await;
        insert_stale_operation(
            &database,
            temporary_id,
            second_tenant,
            "second",
            ModuleOperationStatus::Committed,
            second_key,
        )
        .await;
        insert_claim(
            &database,
            first_tenant,
            "first",
            0,
            Some(first_key),
            Some("2000-01-01T00:00:00Z".into()),
        )
        .await;
        insert_claim(
            &database,
            second_tenant,
            "second",
            0,
            Some(second_key),
            Some("2000-01-01T00:00:00Z".into()),
        )
        .await;
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET id = ?1 WHERE id = ?2",
                vec![id.to_string().into(), temporary_id.into()],
            ))
            .await
            .unwrap();
        assert!(matches!(
            ModuleOperationJournal::reap_stale_page(&database, 1, None).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(raw_journal_status(&database, id).await, "running");
        let text = database
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT status FROM module_operations WHERE id = ?1",
                vec![id.to_string().into()],
            ))
            .await
            .unwrap()
            .unwrap();
        // Excluding history from the sweep is not permission to ignore
        // a conflicting logical ID when validating an eligible candidate.
        assert_eq!(text.try_get::<String>("", "status").unwrap(), "committed");
        assert_eq!(
            StaticTenantLifecycleStore::snapshot(&database, first_tenant, "first")
                .await
                .unwrap()
                .active_idempotency_key,
            Some(first_key)
        );
        assert_eq!(
            StaticTenantLifecycleStore::snapshot(&database, second_tenant, "second")
                .await
                .unwrap()
                .active_idempotency_key,
            Some(second_key)
        );
    }

    #[tokio::test]
    async fn journal_direct_paths_reject_cross_tenant_duplicate_operation_uuid() {
        let database = operation_database().await;
        let tenant_a = Uuid::new_v4();
        let tenant_b = Uuid::new_v4();
        let id = Uuid::from_u128(1);
        let temporary_id = Uuid::from_u128(2);
        insert_stale_operation(
            &database,
            id,
            tenant_a,
            "first",
            ModuleOperationStatus::Validated,
            Uuid::new_v4(),
        )
        .await;
        insert_stale_operation(
            &database,
            temporary_id,
            tenant_b,
            "second",
            ModuleOperationStatus::Validated,
            Uuid::new_v4(),
        )
        .await;
        insert_claim(&database, tenant_a, "first", 0, None, None).await;
        insert_claim(&database, tenant_b, "second", 0, None, None).await;
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET id = ?1 WHERE id = ?2",
                vec![id.to_string().into(), temporary_id.into()],
            ))
            .await
            .unwrap();
        assert!(matches!(
            ModuleOperationJournal::mark_running(&database, id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert!(matches!(
            ModuleOperationJournal::mark_committed_with_result(&database, id, "{}").await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert!(matches!(
            ModuleOperationJournal::result_snapshot(&database, id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert!(matches!(
            ModuleOperationJournal::discard_validated(&database, id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(raw_journal_status(&database, id).await, "validated");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET status = 'committed_hook_failed' WHERE id = ?1",
                vec![id.into()],
            ))
            .await
            .unwrap();
        assert!(matches!(
            ModuleOperationJournal::resolve_post_hook_failure(&database, id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(
            raw_journal_status(&database, id).await,
            "committed_hook_failed"
        );
        let text = database
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT status FROM module_operations WHERE id = ?1",
                vec![id.to_string().into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(text.try_get::<String>("", "status").unwrap(), "validated");
        // Once the conflicting identity is reconciled, the native row can
        // follow the ordinary guarded recovery and read paths.
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "DELETE FROM module_operations WHERE id = ?1",
                vec![id.to_string().into()],
            ))
            .await
            .unwrap();
        assert!(
            ModuleOperationJournal::resolve_post_hook_failure(&database, id)
                .await
                .unwrap()
        );
        assert_eq!(raw_journal_status(&database, id).await, "committed");
        assert_eq!(
            ModuleOperationJournal::result_snapshot(&database, id)
                .await
                .unwrap(),
            None
        );
    }

    async fn assert_direct_journal_identity_rejected(database: &DatabaseConnection, id: Uuid) {
        assert!(
            ModuleOperationJournal::mark_running(database, id)
                .await
                .is_err()
        );
        assert!(
            ModuleOperationJournal::mark_committed_with_result(database, id, "{}")
                .await
                .is_err()
        );
        assert!(
            ModuleOperationJournal::discard_validated(database, id)
                .await
                .is_err()
        );
        assert!(
            ModuleOperationJournal::result_snapshot(database, id)
                .await
                .is_err()
        );
        assert_eq!(raw_journal_status(database, id).await, "validated");
        // Exercise the recovery update from a predecessor it would otherwise
        // be allowed to resolve. All invalid identities must still fail.
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET status = 'committed_hook_failed' WHERE id = ?1",
                vec![id.into()],
            ))
            .await
            .unwrap();
        assert!(
            ModuleOperationJournal::resolve_post_hook_failure(database, id)
                .await
                .is_err()
        );
        assert_eq!(
            raw_journal_status(database, id).await,
            "committed_hook_failed"
        );
    }

    #[tokio::test]
    async fn direct_journal_paths_fail_closed_for_corrupt_sqlite_tenant_identity() {
        for corruption in [
            "missing_parent",
            "duplicate_parent",
            "orphan_alias",
            "legacy_key",
            "malformed_key",
        ] {
            let database = operation_database().await;
            let tenant = Uuid::new_v4();
            let id = Uuid::new_v4();
            insert_stale_operation(
                &database,
                id,
                tenant,
                "forum",
                ModuleOperationStatus::Validated,
                Uuid::new_v4(),
            )
            .await;
            if corruption != "missing_parent" {
                insert_claim(&database, tenant, "seed", 0, None, None).await;
            }
            match corruption {
                "missing_parent" => {}
                "duplicate_parent" => {
                    database
                        .execute_raw(Statement::from_sql_and_values(
                            DbBackend::Sqlite,
                            "INSERT INTO tenants (id) VALUES (?1)",
                            vec![tenant.into()],
                        ))
                        .await
                        .unwrap();
                }
                "orphan_alias" => {
                    let other = Uuid::new_v4();
                    insert_stale_operation(
                        &database,
                        other,
                        tenant,
                        "other",
                        ModuleOperationStatus::Validated,
                        Uuid::new_v4(),
                    )
                    .await;
                    database
                        .execute_raw(Statement::from_sql_and_values(
                            DbBackend::Sqlite,
                            "UPDATE module_operations SET tenant_id = ?1 WHERE id = ?2",
                            vec![tenant.into(), other.into()],
                        ))
                        .await
                        .unwrap();
                }
                "legacy_key" => {
                    database
                        .execute_raw(Statement::from_sql_and_values(
                            DbBackend::Sqlite,
                            "UPDATE module_operations SET idempotency_key = ?1 WHERE id = ?2",
                            vec![Uuid::new_v4().to_string().into(), id.into()],
                        ))
                        .await
                        .unwrap();
                }
                "malformed_key" => {
                    database
                        .execute_raw(Statement::from_sql_and_values(
                            DbBackend::Sqlite,
                            "UPDATE module_operations SET idempotency_key = ?1 WHERE id = ?2",
                            vec![vec![1_u8, 2, 3].into(), id.into()],
                        ))
                        .await
                        .unwrap();
                }
                _ => unreachable!(),
            }
            assert_direct_journal_identity_rejected(&database, id).await;
        }
    }

    #[tokio::test]
    async fn direct_journal_paths_accept_native_and_text_sqlite_tenant_owners() {
        for native in [false, true] {
            let database = operation_database().await;
            let tenant = Uuid::new_v4();
            let id = Uuid::new_v4();
            insert_stale_operation(
                &database,
                id,
                tenant,
                "forum",
                ModuleOperationStatus::Validated,
                Uuid::new_v4(),
            )
            .await;
            if native {
                seed_native_tenant(&database, tenant).await;
                database
                    .execute_raw(Statement::from_sql_and_values(
                        DbBackend::Sqlite,
                        "UPDATE module_operations SET tenant_id = ?1 WHERE id = ?2",
                        vec![tenant.into(), id.into()],
                    ))
                    .await
                    .unwrap();
            } else {
                insert_claim(&database, tenant, "seed", 0, None, None).await;
            }
            ModuleOperationJournal::mark_running(&database, id)
                .await
                .unwrap();
            ModuleOperationJournal::mark_committed_with_result(&database, id, "{}")
                .await
                .unwrap();
            assert_eq!(
                ModuleOperationJournal::result_snapshot(&database, id)
                    .await
                    .unwrap()
                    .as_deref(),
                Some("{}")
            );
            assert!(
                !ModuleOperationJournal::discard_validated(&database, id)
                    .await
                    .unwrap()
            );
        }
    }

    #[tokio::test]
    async fn direct_journal_write_rechecks_tenant_after_other_connection_changes_it() {
        let url = format!(
            "sqlite:file:journal_identity_{}?mode=memory&cache=shared",
            Uuid::new_v4()
        );
        async fn connect(url: &str) -> DatabaseConnection {
            let mut options = sea_orm::ConnectOptions::new(url);
            options.max_connections(1).min_connections(1);
            Database::connect(options).await.unwrap()
        }
        let first = connect(&url).await;
        create_operation_tables(&first).await;
        let second = connect(&url).await;
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        insert_stale_operation(
            &first,
            id,
            tenant,
            "forum",
            ModuleOperationStatus::Validated,
            Uuid::new_v4(),
        )
        .await;
        insert_claim(&first, tenant, "seed", 0, None, None).await;
        assert!(
            ModuleOperationJournal::find(&first, id)
                .await
                .unwrap()
                .is_some()
        );
        // The earlier successful read is no longer authority after another
        // connection adds a conflicting representation of the parent.
        second
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![tenant.into()],
            ))
            .await
            .unwrap();
        assert!(matches!(
            ModuleOperationJournal::mark_running(&first, id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(raw_journal_status(&first, id).await, "validated");
        second
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "DELETE FROM tenants WHERE id = ?1",
                vec![tenant.into()],
            ))
            .await
            .unwrap();
        ModuleOperationJournal::mark_running(&first, id)
            .await
            .unwrap();
        assert_eq!(raw_journal_status(&first, id).await, "running");
    }

    #[tokio::test]
    async fn reaper_retries_failed_page_from_previous_cursor_after_identity_repair() {
        let database = operation_database().await;
        let live_tenant = Uuid::new_v4();
        let missing_tenant = Uuid::new_v4();
        let live_key = Uuid::new_v4();
        let orphan_id = Uuid::from_u128(2);
        insert_stale_operation(
            &database,
            Uuid::from_u128(1),
            live_tenant,
            "live",
            ModuleOperationStatus::Running,
            live_key,
        )
        .await;
        insert_claim(
            &database,
            live_tenant,
            "live",
            0,
            Some(live_key),
            Some(Utc::now().to_rfc3339()),
        )
        .await;
        insert_stale_operation(
            &database,
            orphan_id,
            missing_tenant,
            "orphan",
            ModuleOperationStatus::Running,
            Uuid::new_v4(),
        )
        .await;

        let (first, cursor) = ModuleOperationJournal::reap_stale_page(&database, 1, None)
            .await
            .unwrap();
        assert_eq!(first.scanned, 1);
        let cursor = cursor.expect("full page has continuation");
        assert!(matches!(
            ModuleOperationJournal::reap_stale_page(&database, 1, Some(&cursor)).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
        assert_eq!(raw_journal_status(&database, orphan_id).await, "running");
        // Restore the missing tenant owner identity without creating a claim
        // for the orphan, then retry exactly the failed page.
        insert_claim(&database, missing_tenant, "tenant-seed", 0, None, None).await;
        let (repaired, _) = ModuleOperationJournal::reap_stale_page(&database, 1, Some(&cursor))
            .await
            .unwrap();
        assert_eq!(repaired.orphaned, 1);
        assert_eq!(raw_journal_status(&database, orphan_id).await, "orphaned");
    }

    #[tokio::test]
    async fn reaper_handles_native_sqlite_tenant_claims_without_orphaning_live_work() {
        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        let operation_id = Uuid::new_v4();
        let key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            operation_id,
            tenant_id,
            "native",
            ModuleOperationStatus::Running,
            key,
        )
        .await;
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET tenant_id = ?1 WHERE id = ?2",
                vec![tenant_id.into(), operation_id.into()],
            ))
            .await
            .unwrap();
        database.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO module_static_tenant_lifecycle (tenant_id, module_slug, revision, active_idempotency_key, active_claimed_at) VALUES (?1, 'native', 0, ?2, ?3)",
            vec![tenant_id.into(), key.to_string().into(), Utc::now().to_rfc3339().into()],
        )).await.unwrap();
        let live = ModuleOperationJournal::reap_stale(&database, 10)
            .await
            .unwrap();
        assert_eq!(live.orphaned, 0);
        assert_eq!(
            ModuleOperationJournal::find(&database, operation_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            ModuleOperationStatus::Running
        );
        database.execute_unprepared("UPDATE module_static_tenant_lifecycle SET active_claimed_at = '2000-01-01T00:00:00Z'").await.unwrap();
        let expired = ModuleOperationJournal::reap_stale(&database, 10)
            .await
            .unwrap();
        assert_eq!(expired.orphaned, 1);
        assert_eq!(expired.released_claims, 0);
        let retained = database.query_one_raw(Statement::from_string(DbBackend::Sqlite,
            "SELECT active_idempotency_key FROM module_static_tenant_lifecycle WHERE module_slug = 'native'".to_string())).await.unwrap().unwrap();
        assert_eq!(
            retained
                .try_get::<String>("", "active_idempotency_key")
                .unwrap(),
            key.to_string()
        );
    }

    #[tokio::test]
    async fn reaper_orphans_only_operations_without_a_live_matching_claim() {
        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        let stale_claimed_at = Some("2000-01-01T00:00:00.000+00:00".to_string());
        let live_claimed_at = Some(Utc::now().to_rfc3339());

        let orphan_expired_id = Uuid::new_v4();
        let orphan_expired_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            orphan_expired_id,
            tenant_id,
            "orphan-expired",
            ModuleOperationStatus::Running,
            orphan_expired_key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "orphan-expired",
            0,
            Some(orphan_expired_key),
            stale_claimed_at.clone(),
        )
        .await;

        let orphan_mismatch_id = Uuid::new_v4();
        let orphan_mismatch_key = Uuid::new_v4();
        let other_claim_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            orphan_mismatch_id,
            tenant_id,
            "orphan-mismatch",
            ModuleOperationStatus::Validated,
            orphan_mismatch_key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "orphan-mismatch",
            0,
            Some(other_claim_key),
            stale_claimed_at.clone(),
        )
        .await;

        let committed_unknown_id = Uuid::new_v4();
        let committed_unknown_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            committed_unknown_id,
            tenant_id,
            "committed-unknown",
            ModuleOperationStatus::CommittedHookPending,
            committed_unknown_key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "committed-unknown",
            1,
            Some(committed_unknown_key),
            stale_claimed_at.clone(),
        )
        .await;

        let failed_claim_id = Uuid::new_v4();
        let failed_claim_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            failed_claim_id,
            tenant_id,
            "failed-claim",
            ModuleOperationStatus::Failed,
            failed_claim_key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "failed-claim",
            0,
            Some(failed_claim_key),
            stale_claimed_at.clone(),
        )
        .await;

        let live_running_id = Uuid::new_v4();
        let live_running_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            live_running_id,
            tenant_id,
            "live-running",
            ModuleOperationStatus::Running,
            live_running_key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "live-running",
            0,
            Some(live_running_key),
            live_claimed_at.clone(),
        )
        .await;

        let live_committed_id = Uuid::new_v4();
        let live_committed_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            live_committed_id,
            tenant_id,
            "live-committed",
            ModuleOperationStatus::CommittedHookPending,
            live_committed_key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "live-committed",
            1,
            Some(live_committed_key),
            live_claimed_at,
        )
        .await;

        let terminal_committed_id = Uuid::new_v4();
        let terminal_committed_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            terminal_committed_id,
            tenant_id,
            "terminal-committed",
            ModuleOperationStatus::Committed,
            terminal_committed_key,
        )
        .await;
        insert_claim(&database, tenant_id, "terminal-committed", 1, None, None).await;

        let terminal_committed_claim_id = Uuid::new_v4();
        let terminal_committed_claim_key = Uuid::new_v4();
        insert_stale_operation(
            &database,
            terminal_committed_claim_id,
            tenant_id,
            "terminal-committed-claim",
            ModuleOperationStatus::Committed,
            terminal_committed_claim_key,
        )
        .await;
        insert_claim(
            &database,
            tenant_id,
            "terminal-committed-claim",
            1,
            Some(terminal_committed_claim_key),
            stale_claimed_at,
        )
        .await;

        let report =
            ModuleOperationJournal::reap_stale(&database, MAX_STALE_MODULE_OPERATIONS_PER_REAP)
                .await
                .expect("stale operation reap");
        assert_eq!(report.scanned, 5);
        assert_eq!(report.orphaned, 2);
        assert_eq!(report.committed_hook_unknown, 1);
        assert_eq!(report.released_claims, 0);
        assert!(report.has_changes());

        for (operation_id, expected_status) in [
            (orphan_expired_id, ModuleOperationStatus::Orphaned),
            (orphan_mismatch_id, ModuleOperationStatus::Orphaned),
            (
                committed_unknown_id,
                ModuleOperationStatus::CommittedHookFailed,
            ),
            (failed_claim_id, ModuleOperationStatus::Failed),
            (live_running_id, ModuleOperationStatus::Running),
            (
                live_committed_id,
                ModuleOperationStatus::CommittedHookPending,
            ),
            (terminal_committed_id, ModuleOperationStatus::Committed),
            (
                terminal_committed_claim_id,
                ModuleOperationStatus::Committed,
            ),
        ] {
            let operation = ModuleOperationJournal::find(&database, operation_id)
                .await
                .expect("reaped operation lookup")
                .expect("reaped operation exists");
            assert_eq!(operation.status, expected_status);
        }

        for (module_slug, expected_key) in [
            ("orphan-expired", Some(orphan_expired_key)),
            ("orphan-mismatch", Some(other_claim_key)),
            ("committed-unknown", Some(committed_unknown_key)),
            ("failed-claim", Some(failed_claim_key)),
            ("live-running", Some(live_running_key)),
            ("live-committed", Some(live_committed_key)),
            ("terminal-committed", None),
            (
                "terminal-committed-claim",
                Some(terminal_committed_claim_key),
            ),
        ] {
            let claim = StaticTenantLifecycleStore::snapshot(&database, tenant_id, module_slug)
                .await
                .expect("lifecycle claim snapshot");
            assert_eq!(claim.active_idempotency_key, expected_key);
        }
    }

    #[tokio::test]
    async fn expired_journal_claim_is_not_replayed_or_stolen() {
        let database = operation_database().await;
        let tenant = Uuid::new_v4();
        let old = Uuid::new_v4();
        insert_claim(
            &database,
            tenant,
            "expired",
            0,
            Some(old),
            Some("2000-01-01T00:00:00Z".into()),
        )
        .await;
        for key in [old, Uuid::new_v4()] {
            assert!(matches!(
                StaticTenantLifecycleStore::claim(&database, tenant, "expired", 0, key).await,
                Err(StaticTenantLifecycleStoreError::OperationInProgress { .. })
            ));
        }
        assert_eq!(
            StaticTenantLifecycleStore::snapshot(&database, tenant, "expired")
                .await
                .unwrap()
                .active_idempotency_key,
            Some(old)
        );
    }

    #[tokio::test]
    async fn already_held_claim_still_requires_the_current_revision() {
        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        let idempotency_key = Uuid::new_v4();
        insert_claim(
            &database,
            tenant_id,
            "already-held",
            3,
            Some(idempotency_key),
            Some(Utc::now().to_rfc3339()),
        )
        .await;

        let stale = StaticTenantLifecycleStore::claim(
            &database,
            tenant_id,
            "already-held",
            2,
            idempotency_key,
        )
        .await;
        assert!(matches!(
            stale,
            Err(StaticTenantLifecycleStoreError::RevisionConflict {
                expected: 2,
                current: 3,
                ..
            })
        ));

        let current = StaticTenantLifecycleStore::claim(
            &database,
            tenant_id,
            "already-held",
            3,
            idempotency_key,
        )
        .await
        .expect("current already-held claim");
        assert!(matches!(
            current,
            StaticTenantLifecycleClaim::AlreadyHeld(snapshot)
                if snapshot.revision == 3
                    && snapshot.active_idempotency_key == Some(idempotency_key)
        ));
    }

    #[tokio::test]
    async fn journal_refuses_legacy_or_duplicate_uuid_encodings_before_reexecution() {
        for column in ["tenant_id", "idempotency_key", "id"] {
            let database = operation_database().await;
            let tenant_id = Uuid::new_v4();
            seed_native_tenant(&database, tenant_id).await;
            let key = Uuid::new_v4();
            let request = operation_request(tenant_id, "journal", key);
            let recorded = ModuleOperationJournal::record(&database, request.clone())
                .await
                .unwrap();
            let legacy = match column {
                "tenant_id" => tenant_id,
                "idempotency_key" => key,
                "id" => recorded.id,
                _ => unreachable!(),
            };
            database
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    format!("UPDATE module_operations SET {column} = ?1 WHERE id = ?2"),
                    vec![legacy.to_string().to_uppercase().into(), recorded.id.into()],
                ))
                .await
                .unwrap();
            assert!(
                matches!(
                    ModuleOperationJournal::record_idempotent(&database, request.clone()).await,
                    Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
                ),
                "legacy {column} must fail before inserting a second operation"
            );
            assert!(matches!(
                ModuleOperationJournal::find(&database, recorded.id).await,
                Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
            ));
            let row = database
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    "SELECT COUNT(*) AS count FROM module_operations",
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.try_get::<i64>("", "count").unwrap(), 1);
        }

        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        seed_native_tenant(&database, tenant_id).await;
        let key = Uuid::new_v4();
        let request = operation_request(tenant_id, "journal", key);
        let original = ModuleOperationJournal::record(&database, request.clone())
            .await
            .unwrap();
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_operations SET tenant_id = ?1 WHERE id = ?2",
                vec![tenant_id.to_string().into(), original.id.into()],
            ))
            .await
            .unwrap();
        database.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO module_operations (id, tenant_id, module_slug, requested_enabled, previous_effective_enabled, status, idempotency_key, expected_revision) VALUES (?1, ?2, 'journal', TRUE, FALSE, 'validated', ?3, 0)",
            vec![Uuid::new_v4().into(), tenant_id.into(), key.into()],
        )).await.unwrap();
        assert!(matches!(
            ModuleOperationJournal::record_idempotent(&database, request).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));

        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        let operation_id = Uuid::new_v4();
        let unsupported_parent = format!("invalid:uuid:{tenant_id}");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenants (id) VALUES (?1)",
                vec![unsupported_parent.clone().into()],
            ))
            .await
            .unwrap();
        database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO module_operations (id, tenant_id, module_slug, requested_enabled, previous_effective_enabled, status, idempotency_key, expected_revision) VALUES (?1, ?2, 'journal', TRUE, FALSE, 'validated', ?3, 0)",
            vec![operation_id.into(), unsupported_parent.into(), Uuid::new_v4().into()])).await.unwrap();
        assert!(matches!(
            ModuleOperationJournal::find(&database, operation_id).await,
            Err(ModuleOperationStoreError::UnverifiableSqliteIdentity)
        ));
    }

    #[tokio::test]
    async fn journal_insert_narrows_only_unique_violations_and_types_transitions() {
        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        seed_native_tenant(&database, tenant_id).await;
        let idempotency_key = Uuid::new_v4();
        let request = operation_request(tenant_id, "journal", idempotency_key);

        let recorded = match ModuleOperationJournal::record_idempotent(&database, request.clone())
            .await
            .expect("initial journal record")
        {
            ModuleOperationRecordOutcome::Recorded(record) => record,
            ModuleOperationRecordOutcome::Replayed(_) => {
                panic!("the first journal insert must be recorded")
            }
        };

        assert!(matches!(
            ModuleOperationJournal::record(&database, request.clone()).await,
            Err(ModuleOperationStoreError::UniqueViolation(_))
        ));

        let replayed = match ModuleOperationJournal::record_idempotent(&database, request.clone())
            .await
            .expect("journal replay")
        {
            ModuleOperationRecordOutcome::Replayed(record) => record,
            ModuleOperationRecordOutcome::Recorded(_) => {
                panic!("an exact retry must replay the existing journal row")
            }
        };
        assert_eq!(replayed.id, recorded.id);
        // All journal replay paths must apply the same actor identity check,
        // including the path following a concurrent uniqueness conflict.
        for actor in [Some("other-operator".to_string()), None] {
            let different_actor = ModuleOperationRequest {
                requested_by: actor,
                ..request.clone()
            };
            assert!(matches!(
                ModuleOperationJournal::record_idempotent(&database, different_actor.clone()).await,
                Err(ModuleOperationStoreError::IdempotencyConflict)
            ));
            assert!(matches!(
                ModuleOperationJournal::replay_idempotent(&database, &different_actor).await,
                Err(ModuleOperationStoreError::IdempotencyConflict)
            ));
            assert!(matches!(
                ModuleOperationJournal::replay_idempotent_command(&database, &different_actor)
                    .await,
                Err(ModuleOperationStoreError::IdempotencyConflict)
            ));
        }
        let changed_observability = ModuleOperationRequest {
            trace_id: Some("different trace".to_string()),
            correlation_id: Uuid::new_v4().to_string(),
            previous_effective_enabled: true,
            ..request.clone()
        };
        assert_eq!(
            ModuleOperationJournal::replay_idempotent(&database, &changed_observability)
                .await
                .unwrap()
                .unwrap()
                .id,
            recorded.id
        );
        assert_eq!(
            ModuleOperationJournal::replay_idempotent_command(&database, &changed_observability)
                .await
                .unwrap()
                .unwrap()
                .id,
            recorded.id
        );

        ModuleOperationJournal::mark_failed(&database, recorded.id, "failed")
            .await
            .expect("mark journal failed");
        assert!(matches!(
            ModuleOperationJournal::mark_running(&database, recorded.id).await,
            Err(ModuleOperationStoreError::InvalidStatusTransition {
                current: ModuleOperationStatus::Failed,
                requested: ModuleOperationStatus::Running,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn discard_validated_only_removes_an_unstarted_operation() {
        let database = operation_database().await;
        let tenant_id = Uuid::new_v4();
        seed_native_tenant(&database, tenant_id).await;
        let discarded = ModuleOperationJournal::record(
            &database,
            operation_request(tenant_id, "discarded", Uuid::new_v4()),
        )
        .await
        .expect("discarded operation record");
        assert!(
            ModuleOperationJournal::discard_validated(&database, discarded.id)
                .await
                .expect("discard validated operation")
        );
        assert!(
            ModuleOperationJournal::find(&database, discarded.id)
                .await
                .expect("discarded operation lookup")
                .is_none()
        );

        let running = ModuleOperationJournal::record(
            &database,
            operation_request(tenant_id, "running", Uuid::new_v4()),
        )
        .await
        .expect("running operation record");
        ModuleOperationJournal::mark_running(&database, running.id)
            .await
            .expect("mark operation running");
        assert!(
            !ModuleOperationJournal::discard_validated(&database, running.id)
                .await
                .expect("running operation cannot be discarded")
        );
    }
}
