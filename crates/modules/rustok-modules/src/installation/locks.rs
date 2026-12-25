use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use uuid::Uuid;

use crate::TransitionCheckpointStore;
use crate::backend::SupportedBackend;

use super::error::ModuleInstallationError;
use super::helpers::scope_kind_and_optional_tenant;
use super::types::ModuleInstallationScope;

/// Refuses a plain serving-selection mutation while an unresolved
/// governed transition owns an overlapping scope for the slug. Platform
/// mutations check all tenant checkpoints; tenant mutations check their own
/// tenant and platform. Callers must hold the shared platform/tenant locks in
/// their transaction. This guard is still not a fence against direct store or
/// SQL writes that bypass those locks. Governed activation instead revalidates
/// its exact checkpoint.
pub(super) async fn assert_no_unresolved_governed_checkpoint<C: ConnectionTrait>(
    connection: &C,
    scope: &ModuleInstallationScope,
    module_slug: &str,
    action: &str,
) -> Result<(), ModuleInstallationError> {
    assert_no_other_unresolved_governed_checkpoint(connection, scope, module_slug, action, None)
        .await
}

pub(super) async fn assert_no_other_unresolved_governed_checkpoint<C: ConnectionTrait>(
    connection: &C,
    scope: &ModuleInstallationScope,
    module_slug: &str,
    action: &str,
    allowed_operation: Option<Uuid>,
) -> Result<(), ModuleInstallationError> {
    let fences = match scope {
        ModuleInstallationScope::Tenant { tenant_id } => {
            TransitionCheckpointStore::list_active_checkpoints_for_slug_and_tenant_or_platform(
                connection,
                module_slug,
                *tenant_id,
            )
            .await
        }
        ModuleInstallationScope::Platform => {
            TransitionCheckpointStore::list_active_checkpoints_for_slug(connection, module_slug)
                .await
        }
    }
    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if let Some(checkpoint) = fences
        .iter()
        .find(|checkpoint| Some(checkpoint.operation_id) != allowed_operation)
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
            "artifact {action} is fenced by unresolved governed transition `{}`",
            checkpoint.operation_id
        )));
    }
    Ok(())
}

pub(crate) async fn active_predecessor_installation<C: ConnectionTrait>(
    connection: &C,
    scope: &ModuleInstallationScope,
    slug: &str,
    backend: SupportedBackend,
) -> Result<Option<Uuid>, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
    let sql = format!(
        "SELECT installation.installation_id \
         FROM module_artifact_installations installation \
         JOIN module_artifact_admissions admission \
           ON admission.installation_id = installation.installation_id \
         WHERE installation.scope_kind = {} \
           AND ((installation.tenant_id IS NULL AND {} IS NULL) \
                OR installation.tenant_id = {}) \
           AND installation.slug = {} \
           AND admission.status = 'active' \
           AND NOT EXISTS ( \
               SELECT 1 FROM module_artifact_uninstall_operations uninstall \
               WHERE uninstall.installation_id = installation.installation_id \
           ) \
         LIMIT 2",
        backend.placeholder(1),
        backend.placeholder(2),
        backend.placeholder(3),
        backend.placeholder(4),
    );
    let values = vec![
        scope_kind.into(),
        backend.optional_uuid_value(tenant_id),
        backend.optional_uuid_value(tenant_id),
        slug.into(),
    ];
    let rows = connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => match backend {
            SupportedBackend::Postgres => row
                .try_get("", "installation_id")
                .map(Some)
                .map_err(|error| ModuleInstallationError::Store(error.to_string())),
            SupportedBackend::Sqlite => row
                .try_get::<String>("", "installation_id")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
                .parse::<Uuid>()
                .map(Some)
                .map_err(|error| ModuleInstallationError::Store(error.to_string())),
        },
        _ => Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback predecessor is ambiguous because the scope has multiple active installations"
                .into(),
        )),
    }
}

/// The platform lock must precede the tenant lock: platform transitions
/// influence tenant selections. Requiring a transaction ensures both locks
/// survive the subsequent checkpoint check and serving write. A journal claim
/// is admitted under the same platform lock, so an overlapping live or stale
/// claim blocks serving mutations until the lifecycle owner clears it.
/// This does not fence hooks whose claim has already been reclaimed or cleared.
pub(crate) async fn acquire_artifact_serving_locks(
    transaction: &DatabaseTransaction,
    scope: &ModuleInstallationScope,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    acquire_artifact_activation_lock(transaction, &ModuleInstallationScope::Platform, slug).await?;
    if matches!(scope, ModuleInstallationScope::Tenant { .. }) {
        acquire_artifact_activation_lock(transaction, scope, slug).await?;
    }
    require_no_artifact_serving_journal_claim(transaction, scope, slug).await
}

/// Checks the journal only after the caller owns the canonical slug fences.
pub(super) async fn require_no_artifact_serving_journal_claim(
    transaction: &DatabaseTransaction,
    scope: &ModuleInstallationScope,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    if crate::lifecycle_transition_fence::has_journal_claim(transaction, scope, slug)
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
            "artifact serving mutation for `{slug}` is fenced by an overlapping lifecycle journal claim"
        )));
    }
    Ok(())
}

/// Serializes activation for one `(scope, slug)` via an upserted lock row:
/// the row lock taken by the `DO UPDATE` is held until the caller's
/// transaction ends. Lock rows are intentionally permanent tombstones —
/// one small row per `(scope, slug)` ever activated. Deleting a row when a
/// slug's last installation is uninstalled would race a concurrent
/// transaction that is blocked waiting on that same row lock, so the
/// bounded tombstone is the correct lifecycle.
pub(crate) async fn acquire_artifact_activation_lock<C: ConnectionTrait>(
    connection: &C,
    scope: &ModuleInstallationScope,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    let backend = SupportedBackend::new(connection.get_database_backend())
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let (scope_kind, scope_tenant_key) = match scope {
        ModuleInstallationScope::Platform => ("platform", "platform".to_string()),
        ModuleInstallationScope::Tenant { tenant_id } => ("tenant", tenant_id.to_string()),
    };
    // Both platform and tenant rows share the slug's advisory gate. The
    // canonical platform-first caller already owns it for tenant admission;
    // reacquisition is transaction-local. Raw fence births use the same
    // nonblocking gate, including tenant rows.
    if backend == SupportedBackend::Postgres {
        acquire_postgres_activation_fence(connection, scope_kind, &scope_tenant_key, slug).await?;
    }
    let sql = match backend {
        SupportedBackend::Postgres => {
            "INSERT INTO module_artifact_activation_locks \
            (scope_kind, scope_tenant_key, slug) VALUES ($1,$2,$3) \
            ON CONFLICT (scope_kind, scope_tenant_key, slug) DO UPDATE SET slug = EXCLUDED.slug"
        }
        // The INSERT statement reserves the SQLite writer even when the
        // permanent row already exists. Avoid a conflicting INSERT so the
        // database can distinguish new identity from REPLACE/reset attempts.
        SupportedBackend::Sqlite => {
            "INSERT INTO module_artifact_activation_locks \
            (scope_kind, scope_tenant_key, slug) SELECT ?1,?2,?3 WHERE NOT EXISTS \
            (SELECT 1 FROM module_artifact_activation_locks \
             WHERE scope_kind = ?1 AND scope_tenant_key = ?2 AND slug = ?3)"
        }
    };
    let result = connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            vec![
                scope_kind.into(),
                scope_tenant_key.clone().into(),
                slug.into(),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    match (backend, result.rows_affected()) {
        (_, 1) => Ok(()),
        (SupportedBackend::Sqlite, 0) => {
            // Zero is legitimate only when the exact fence already exists.
            // A suppressed first insert must never authorize a missing fence.
            let existing = connection
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    "SELECT 1 AS present FROM module_artifact_activation_locks \
                 WHERE scope_kind = ?1 AND scope_tenant_key = ?2 AND slug = ?3",
                    vec![scope_kind.into(), scope_tenant_key.into(), slug.into()],
                ))
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            if existing.is_some() {
                Ok(())
            } else {
                Err(ModuleInstallationError::Store(
                    "artifact activation fence was not created".into(),
                ))
            }
        }
        // PostgreSQL's UPSERT must insert or update exactly one row. A
        // suppressed UPDATE is not equivalent to successful reservation.
        _ => Err(ModuleInstallationError::Store(
            "artifact activation fence was not acquired".into(),
        )),
    }
}

async fn acquire_postgres_activation_fence<C: ConnectionTrait>(
    connection: &C,
    scope_kind: &str,
    scope_tenant_key: &str,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    rustok_core::module::lock_postgres_module_slug_for_write(connection, slug)
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    // Reserve the eventual UPSERT relation mode without waiting. A
    // maintenance transaction may hold the table and be waiting for
    // our slug gate. Also avoid waiting on an explicit tuple lock
    // acquired outside the canonical slug-first protocol.
    connection
        .execute_unprepared(
            "LOCK TABLE module_artifact_activation_locks IN ROW EXCLUSIVE MODE NOWAIT",
        )
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let visibility = connection
        .query_one_raw(Statement::from_string(
            sea_orm::DbBackend::Postgres,
            "SELECT row_security_active('module_artifact_activation_locks'::regclass) AS restricted",
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::Store("artifact activation fence visibility unavailable".into())
        })?;
    if visibility
        .try_get::<bool>("", "restricted")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
    {
        return Err(ModuleInstallationError::Store(
            "artifact activation fence visibility incomplete".into(),
        ));
    }
    connection
        .query_one_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Postgres,
            "SELECT 1 AS present FROM module_artifact_activation_locks WHERE scope_kind = $1 AND scope_tenant_key = $2 AND slug = $3 FOR UPDATE NOWAIT",
            vec![scope_kind.into(), scope_tenant_key.to_owned().into(), slug.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(())
}

/// Reserve the registry release continuity witness before any request or
/// release row is locked. The platform slug advisory/activation fence must
/// already be held by `acquire_artifact_activation_lock`.
///
/// PostgreSQL's release triggers verify that both this relation mode and the
/// platform fence are already held; they never acquire an earlier-ranked lock
/// after PostgreSQL has locked the release tuple.
pub(crate) async fn acquire_registry_release_authority_fence<C: ConnectionTrait>(
    connection: &C,
    slug: &str,
    version: &str,
) -> Result<(), ModuleInstallationError> {
    if slug.trim().is_empty() || version.trim().is_empty() {
        return Err(ModuleInstallationError::Store(
            "registry release authority fence requires a slug and version".into(),
        ));
    }
    let backend = SupportedBackend::new(connection.get_database_backend())
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;

    if backend == SupportedBackend::Postgres {
        verify_postgres_release_authority_preconditions(connection, backend, slug).await?;
    } else {
        let platform_fence = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                "SELECT 1 AS held FROM module_artifact_activation_locks
                 WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform' AND slug = ?1",
                vec![slug.to_owned().into()],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if platform_fence.is_none() {
            return Err(ModuleInstallationError::Store(
                "platform activation fence must exist before the release authority fence".into(),
            ));
        }
    }

    let (sql, values) = match backend {
        SupportedBackend::Postgres => (
            "SELECT revision FROM registry_release_authority_revisions \
             WHERE slug = $1 AND version = $2 FOR UPDATE NOWAIT",
            vec![slug.to_owned().into(), version.to_owned().into()],
        ),
        SupportedBackend::Sqlite => (
            "SELECT revision, typeof(revision) AS revision_storage \
             FROM registry_release_authority_revisions WHERE slug = ?1 AND version = ?2",
            vec![slug.to_owned().into(), version.to_owned().into()],
        ),
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if let Some(row) = row {
        if backend == SupportedBackend::Sqlite {
            let storage: String = row
                .try_get("", "revision_storage")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            if storage != "integer" {
                return Err(ModuleInstallationError::Store(
                    "registry release authority witness revision storage is invalid".into(),
                ));
            }
        }
        let revision: i64 = row
            .try_get("", "revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if revision <= 0 {
            return Err(ModuleInstallationError::Store(
                "registry release authority witness revision is invalid".into(),
            ));
        }
        if revision == i64::MAX {
            return Err(ModuleInstallationError::Store(
                "registry release authority witness revision is exhausted".into(),
            ));
        }
    }
    Ok(())
}

async fn verify_postgres_release_authority_preconditions<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    let platform_fence = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "SELECT
                EXISTS (
                    SELECT 1 FROM pg_locks
                    WHERE locktype = 'advisory' AND pid = pg_backend_pid()
                      AND granted AND mode = 'ExclusiveLock' AND objsubid = 1
                      AND classid::bigint = ((hashtextextended('rustok:module-artifact-platform:' || $1, 0) >> 32) & 4294967295)
                      AND objid::bigint = (hashtextextended('rustok:module-artifact-platform:' || $1, 0) & 4294967295)
                ) AS advisory_held,
                EXISTS (
                    SELECT 1 FROM pg_locks
                    WHERE locktype = 'relation' AND pid = pg_backend_pid()
                      AND relation = 'module_artifact_activation_locks'::regclass
                      AND mode = 'RowExclusiveLock' AND granted
                ) AS activation_table_held,
                EXISTS (
                    SELECT 1 FROM module_artifact_activation_locks
                    WHERE scope_kind = 'platform' AND scope_tenant_key = 'platform'
                      AND slug = $1
                ) AS activation_row_exists,
                NOT row_security_active('module_artifact_activation_locks'::regclass) AS visible",
            vec![slug.to_owned().into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::Store(
                "platform slug fence visibility unavailable".into(),
            )
        })?;
    let advisory_held: bool = platform_fence
        .try_get("", "advisory_held")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let activation_table_held: bool = platform_fence
        .try_get("", "activation_table_held")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let activation_row_exists: bool = platform_fence
        .try_get("", "activation_row_exists")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let visible: bool = platform_fence
        .try_get("", "visible")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if !advisory_held || !activation_table_held || !activation_row_exists || !visible {
        return Err(ModuleInstallationError::Store(
            "platform slug advisory and activation fences must be acquired before the release authority fence".into(),
        ));
    }

    connection
        .execute_unprepared(
            "LOCK TABLE registry_release_authority_revisions IN ROW EXCLUSIVE MODE NOWAIT",
        )
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let visibility = connection
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            "SELECT row_security_active('registry_release_authority_revisions'::regclass) AS restricted",
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::Store(
                "registry release authority witness visibility unavailable".into(),
            )
        })?;
    if visibility
        .try_get::<bool>("", "restricted")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
    {
        return Err(ModuleInstallationError::Store(
            "registry release authority witness visibility incomplete".into(),
        ));
    }
    Ok(())
}

/// A host-only continuity fence for effective selection. Installation and
/// tenant lifecycle revisions still own their individual aggregates; this
/// generation also detects a temporary shadow selection of another identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactSelectionGeneration {
    tenant_id: Uuid,
    slug: String,
    platform: u64,
    tenant: u64,
}

impl ArtifactSelectionGeneration {
    pub async fn capture(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        slug: &str,
    ) -> Result<Self, ModuleInstallationError> {
        Self::load_on(db, tenant_id, slug).await
    }

    pub(crate) async fn load_on(
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        slug: &str,
    ) -> Result<Self, ModuleInstallationError> {
        if tenant_id.is_nil() || slug.is_empty() {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "selection generation requires a tenant and slug".into(),
            ));
        }
        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let row = db.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT COALESCE(MAX(CASE WHEN scope_kind = 'platform' THEN selection_generation END), 0) AS platform_generation, \
                 COALESCE(MAX(CASE WHEN scope_kind = 'tenant' THEN selection_generation END), 0) AS tenant_generation \
                 FROM module_artifact_activation_locks WHERE slug = {p1} AND \
                 ((scope_kind = 'platform' AND scope_tenant_key = 'platform') OR \
                  (scope_kind = 'tenant' AND scope_tenant_key = {p2}))"
            ),
            vec![slug.to_string().into(), tenant_id.to_string().into()],
        )).await.map_err(|error| ModuleInstallationError::Store(error.to_string()))?
            .ok_or_else(|| ModuleInstallationError::Store("selection generation query returned no row".into()))?;
        let revision = |column: &str| -> Result<u64, ModuleInstallationError> {
            let value: i64 = row
                .try_get("", column)
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            u64::try_from(value).map_err(|_| {
                ModuleInstallationError::Store("negative artifact selection generation".into())
            })
        };
        Ok(Self {
            tenant_id,
            slug: slug.to_string(),
            platform: revision("platform_generation")?,
            tenant: revision("tenant_generation")?,
        })
    }

    pub async fn is_current(
        &self,
        db: &DatabaseConnection,
    ) -> Result<bool, ModuleInstallationError> {
        Ok(Self::load_on(db, self.tenant_id, &self.slug).await? == *self)
    }

    pub(crate) async fn require_locked_on(
        &self,
        tx: &DatabaseTransaction,
    ) -> Result<(), ModuleInstallationError> {
        if Self::load_on(tx, self.tenant_id, &self.slug).await? != *self {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "artifact selection generation is stale".into(),
            ));
        }
        Ok(())
    }

    /// Single-root owner lifecycle path. Serving closures lock all slugs
    /// first in canonical order and call require_locked_on instead.
    pub async fn require_current_on(
        &self,
        tx: &DatabaseTransaction,
    ) -> Result<(), ModuleInstallationError> {
        crate::backend::set_tenant_scope(tx, self.tenant_id)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        acquire_artifact_activation_lock(tx, &ModuleInstallationScope::Platform, &self.slug)
            .await?;
        acquire_artifact_activation_lock(
            tx,
            &ModuleInstallationScope::Tenant {
                tenant_id: self.tenant_id,
            },
            &self.slug,
        )
        .await?;
        self.require_locked_on(tx).await
    }
}

/// Advance exactly the affected scope under its already-held activation lock.
/// The caller commits it with the successful serving mutation and receipt.
/// A lock-only read, idempotent replay, or rollback must never advance it.
pub(super) async fn advance_artifact_selection_generation(
    tx: &DatabaseTransaction,
    scope: &ModuleInstallationScope,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    let backend = SupportedBackend::new(tx.get_database_backend())
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let (scope_kind, scope_tenant_key) = match scope {
        ModuleInstallationScope::Platform => ("platform", "platform".to_string()),
        ModuleInstallationScope::Tenant { tenant_id } => ("tenant", tenant_id.to_string()),
    };
    let updated = tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "UPDATE module_artifact_activation_locks SET selection_generation = selection_generation + 1 \
             WHERE scope_kind = {} AND scope_tenant_key = {} AND slug = {} \
             AND selection_generation < 9223372036854775807",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
        ),
        vec![scope_kind.into(), scope_tenant_key.into(), slug.to_string().into()],
    )).await.map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if updated.rows_affected() != 1 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "artifact selection generation is missing or exhausted".into(),
        ));
    }
    Ok(())
}
