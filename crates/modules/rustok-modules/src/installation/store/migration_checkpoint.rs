use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value as SqlValue};

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::trust::sha256_digest;
use crate::{ArtifactDataError, ArtifactDataMigrationCheckpointStore};

use super::super::commands::ArtifactMigrationCheckpointRequest;
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    bool_from_row, configure_rls_scope, installation_scope_predicate, positive_revision,
    scope_kind_and_optional_tenant, validate_lifecycle_command,
};
use super::super::locks::acquire_artifact_activation_lock;
use super::super::types::ModuleInstallationScope;
use super::SeaOrmArtifactInstallationStore;

pub(in super::super) const MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES: usize = 16 * 1024;

#[async_trait]
impl ArtifactDataMigrationCheckpointStore for SeaOrmArtifactInstallationStore {
    async fn record_data_upgrade_checkpoint(
        &self,
        request: ArtifactMigrationCheckpointRequest,
    ) -> Result<u64, ArtifactDataError> {
        self.record_migration_checkpoint(request)
            .await
            .map_err(|error| ArtifactDataError::MigrationCheckpoint(error.to_string()))
    }
}

impl SeaOrmArtifactInstallationStore {
    /// Persists a data-migration checkpoint with the admission revision CAS.
    /// Once an installation records an irreversible migration, later commands
    /// cannot clear that fact by submitting a false flag.
    pub async fn record_migration_checkpoint(
        &self,
        request: ArtifactMigrationCheckpointRequest,
    ) -> Result<u64, ModuleInstallationError> {
        validate_migration_checkpoint_request(&request)?;
        let request_digest = migration_checkpoint_request_digest(&request)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &request.scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;

        let slug = locate_and_lock_checkpoint_installation(&transaction, backend, &request).await?;
        if let Some(revision) =
            find_checkpoint_replay(&transaction, backend, &request, &request_digest, false).await?
        {
            return Ok(revision);
        }

        let (revision, has_irreversible_migration) =
            load_checkpoint_target(&transaction, backend, &request).await?;
        let next_revision = positive_revision(
            revision.checked_add(1).ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "migration checkpoint revision overflow".into(),
                )
            })?,
            "migration checkpoint",
        )?;
        let operation_id = self.infrastructure.new_id();
        let claimed = claim_checkpoint_operation(
            &transaction,
            backend,
            operation_id,
            &request,
            &request_digest,
            revision,
            next_revision,
        )
        .await?;
        if !claimed {
            return find_checkpoint_replay(&transaction, backend, &request, &request_digest, true)
                .await?
                .ok_or_else(|| {
                    ModuleInstallationError::AdmissionRevisionConflict(
                        "migration checkpoint idempotency claim was not retained".into(),
                    )
                });
        }

        let _ = slug;
        persist_checkpoint_update(&transaction, backend, &request, revision).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactMigrationCheckpointed {
                        installation_id: request.installation_id,
                        revision: next_revision,
                        has_irreversible_migration: has_irreversible_migration
                            || request.has_irreversible_migration,
                    },
                ),
            )
            .await
            .map_err(|error| ModuleInstallationError::Outbox(error.to_string()))?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(next_revision)
    }
}

async fn locate_and_lock_checkpoint_installation(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactMigrationCheckpointRequest,
) -> Result<String, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    // Locate without a row lock; then serialize with activation, rollback
    // and reconciliation before taking any admission/installation or FK lock.
    let locator = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug FROM module_artifact_installations installation \
                 WHERE installation.installation_id = {} AND {scope_predicate}",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(request.installation_id),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "migration checkpoint installation is absent or outside its scope".into(),
            )
        })?;
    let slug: String = locator
        .try_get("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    acquire_artifact_activation_lock(transaction, &ModuleInstallationScope::Platform, &slug)
        .await?;
    if let Some(tenant_id) = tenant_id {
        acquire_artifact_activation_lock(
            transaction,
            &ModuleInstallationScope::Tenant { tenant_id },
            &slug,
        )
        .await?;
    }
    // Check the locator again without following a changed identity while
    // holding the old fence. Do not use the serving journal guard here:
    // a checkpoint may be part of an already-admitted lifecycle operation.
    let current = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug FROM module_artifact_installations installation \
                 WHERE installation.installation_id = {} AND {scope_predicate}",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(request.installation_id),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "migration checkpoint installation disappeared".into(),
            )
        })?;
    if current
        .try_get::<String>("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        != slug
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "migration checkpoint installation identity changed".into(),
        ));
    }
    Ok(slug)
}

async fn find_checkpoint_replay(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactMigrationCheckpointRequest,
    request_digest: &str,
    _after_conflict: bool,
) -> Result<Option<u64>, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let operation_scope = installation_scope_predicate(backend, 3, 4);
    let existing = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation.expected_revision, operation.revision, operation.request_digest \
                 FROM module_artifact_migration_checkpoint_operations operation \
                 JOIN module_artifact_installations installation \
                   ON installation.installation_id = operation.installation_id \
                 WHERE operation.installation_id = {} AND operation.idempotency_key = {} \
                   AND {operation_scope}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![
                backend.uuid_value(request.installation_id),
                backend.uuid_value(request.context.idempotency_key),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let expected: i64 = existing
        .try_get("", "expected_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let revision: i64 = existing
        .try_get("", "revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let stored_digest: String = existing
        .try_get("", "request_digest")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if expected != request.expected_revision as i64 || stored_digest != request_digest {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key was already used for a different migration checkpoint command".into(),
        ));
    }
    positive_revision(revision, "migration checkpoint replay").map(Some)
}

async fn load_checkpoint_target(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactMigrationCheckpointRequest,
) -> Result<(i64, bool), ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT admission.revision, admission.status, installation.has_irreversible_migration \
                 FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission ON admission.installation_id = installation.installation_id \
                 WHERE installation.installation_id = {} AND {scope_predicate} \
                 AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                 WHERE uninstall.installation_id = installation.installation_id)",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(request.installation_id),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "installation is absent, uninstalled, or outside the requested scope".into(),
            )
        })?;
    let revision: i64 = row
        .try_get("", "revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let status: String = row
        .try_get("", "status")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let has_irreversible_migration = bool_from_row(&row, backend, "has_irreversible_migration")?;
    if revision != request.expected_revision as i64
        || !matches!(status.as_str(), "admitted" | "installed" | "inactive")
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "migration checkpoint requires an eligible installation at the expected revision"
                .into(),
        ));
    }
    Ok((revision, has_irreversible_migration))
}

async fn claim_checkpoint_operation(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    operation_id: uuid::Uuid,
    request: &ArtifactMigrationCheckpointRequest,
    request_digest: &str,
    revision: i64,
    next_revision: u64,
) -> Result<bool, ModuleInstallationError> {
    let operation_placeholders = match backend {
        SupportedBackend::Postgres => "$1,$2,$3,$4,$5,$6,$7,$8,$9,$10,NOW()",
        SupportedBackend::Sqlite => {
            "?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')"
        }
    };
    let claimed = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_migration_checkpoint_operations \
                 (operation_id, installation_id, expected_revision, revision, request_digest, actor_id, trace_id, correlation_id, reason, idempotency_key, committed_at) \
                 VALUES ({operation_placeholders}) \
                 ON CONFLICT (installation_id, idempotency_key) DO NOTHING"
            ),
            vec![
                backend.uuid_value(operation_id),
                backend.uuid_value(request.installation_id),
                revision.into(),
                (next_revision as i64).into(),
                request_digest.to_owned().into(),
                backend.uuid_value(request.context.actor_id),
                request.context.trace_id.clone().into(),
                backend.uuid_value(request.context.correlation_id),
                request.reason.clone().into(),
                backend.uuid_value(request.context.idempotency_key),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(claimed.rows_affected() == 1)
}

async fn persist_checkpoint_update(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactMigrationCheckpointRequest,
    revision: i64,
) -> Result<(), ModuleInstallationError> {
    let checkpoint = serde_json::to_value(&request.checkpoint)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let update_installation = match backend {
        SupportedBackend::Postgres => {
            "UPDATE module_artifact_installations SET migration_checkpoint = $1, has_irreversible_migration = has_irreversible_migration OR $2 WHERE installation_id = $3"
        }
        SupportedBackend::Sqlite => {
            "UPDATE module_artifact_installations SET migration_checkpoint = ?1, has_irreversible_migration = MAX(has_irreversible_migration, ?2) WHERE installation_id = ?3"
        }
    };
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            update_installation.to_string(),
            vec![
                SqlValue::Json(Some(Box::new(checkpoint))),
                request.has_irreversible_migration.into(),
                backend.uuid_value(request.installation_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let update_admission = format!(
        "UPDATE module_artifact_admissions SET revision = revision + 1 WHERE installation_id = {} AND revision = {}",
        backend.placeholder(1),
        backend.placeholder(2),
    );
    if transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            update_admission,
            vec![backend.uuid_value(request.installation_id), revision.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .rows_affected()
        != 1
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "installation became stale while recording a migration checkpoint".into(),
        ));
    }
    Ok(())
}

pub(in super::super) fn validate_migration_checkpoint_request(
    request: &ArtifactMigrationCheckpointRequest,
) -> Result<(), ModuleInstallationError> {
    validate_lifecycle_command(
        request.installation_id,
        &request.scope,
        request.expected_revision,
        &request.context,
        &request.reason,
    )?;
    if !request.checkpoint.is_object() {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "migration checkpoint requires an object value".into(),
        ));
    }
    let checkpoint_size = serde_json::to_vec(&request.checkpoint)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .len();
    if checkpoint_size > MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
            "migration checkpoint exceeds the {} byte owner metadata limit",
            MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES
        )));
    }
    Ok(())
}

/// Stable owner-command identity for checkpoint idempotency. The checkpoint
/// payload stays private to the installation row; the operation receipt holds
/// only this digest and the authenticated command facts.
pub(super) fn migration_checkpoint_request_digest(
    request: &ArtifactMigrationCheckpointRequest,
) -> Result<String, ModuleInstallationError> {
    let envelope = serde_json::json!({
        "installation_id": request.installation_id,
        "scope": &request.scope,
        "expected_revision": request.expected_revision,
        "checkpoint": &request.checkpoint,
        "has_irreversible_migration": request.has_irreversible_migration,
        "actor_id": request.context.actor_id,
    });
    let bytes = serde_json::to_vec(&envelope)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(sha256_digest(&bytes))
}
