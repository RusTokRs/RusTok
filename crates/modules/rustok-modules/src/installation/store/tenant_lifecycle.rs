use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, TransactionTrait};
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::ArtifactModuleKind;
use crate::backend::SupportedBackend;

use super::super::commands::{
    ArtifactTenantDisableRequest, ArtifactTenantDisableResult, ArtifactTenantEnableRequest,
    ArtifactTenantEnableResult, ArtifactTenantLifecycleCommand, ArtifactTenantLifecycleSnapshot,
};
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    bool_from_row, configure_rls_scope, decode_installed_descriptor, required_uuid_from_row,
    validate_lifecycle_command,
};
use super::super::locks::{
    advance_artifact_selection_generation, assert_no_unresolved_governed_checkpoint,
    require_no_artifact_serving_journal_claim,
};
use super::super::types::ModuleInstallationScope;
use super::SeaOrmArtifactInstallationStore;
use super::dependency_resolution::TenantSelectionFence;

impl SeaOrmArtifactInstallationStore {
    pub async fn disable_artifact_for_tenant(
        &self,
        request: ArtifactTenantDisableRequest,
    ) -> Result<ArtifactTenantDisableResult, ModuleInstallationError> {
        self.set_artifact_tenant_enabled(request.into())
            .await
            .map(|revision| ArtifactTenantDisableResult { revision })
    }

    /// Returns the tenant-specific intent and its next exact CAS precondition
    /// for one admitted Optional artifact. Absence of a row intentionally
    /// means inherited enabled intent, not an implicit persisted selection.
    pub async fn artifact_tenant_lifecycle_snapshot(
        &self,
        installation_id: Uuid,
        tenant_id: Uuid,
    ) -> Result<ArtifactTenantLifecycleSnapshot, ModuleInstallationError> {
        if installation_id.is_nil() || tenant_id.is_nil() {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "artifact tenant lifecycle snapshot requires non-nil installation and tenant identities"
                    .into(),
            ));
        }

        let scope = ModuleInstallationScope::Tenant { tenant_id };
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let tenant_scope = tenant_visible_scope_clause(backend);
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT installation.slug, installation.version, installation.payload_digest, \
                            admission.payload_digest AS admission_payload_digest, \
                            CAST(installation.descriptor AS TEXT) AS descriptor, \
                            lifecycle.enabled, lifecycle.revision \
                     FROM module_artifact_installations installation \
                     JOIN module_artifact_admissions admission \
                       ON admission.installation_id = installation.installation_id \
                     LEFT JOIN module_artifact_tenant_lifecycle lifecycle \
                       ON lifecycle.installation_id = installation.installation_id \
                      AND lifecycle.tenant_id = {} \
                     WHERE installation.installation_id = {} \
                       AND ({tenant_scope}) \
                       AND admission.status IN ('admitted', 'installed', 'active', 'inactive', 'rolled_back') \
                       AND NOT EXISTS ( \
                           SELECT 1 \
                           FROM module_artifact_uninstall_operations uninstall \
                           WHERE uninstall.installation_id = installation.installation_id \
                       )",
                    backend.placeholder(2),
                    backend.placeholder(1),
                ),
                vec![backend.uuid_value(installation_id), backend.uuid_value(tenant_id)],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
            .ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "artifact is unavailable in the requested tenant scope".into(),
                )
            })?;

        let descriptor = decode_installed_descriptor(
            &row,
            "tenant lifecycle descriptor does not match its persisted identity",
        )?;
        if descriptor.module_kind != ArtifactModuleKind::Optional {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "tenant lifecycle changes are allowed only for Optional artifacts".into(),
            ));
        }

        let enabled = match row.try_get::<Option<bool>>("", "enabled") {
            Ok(Some(enabled)) => enabled,
            Ok(None) => true,
            Err(error) => {
                return Err(ModuleInstallationError::Store(error.to_string()));
            }
        };
        let persisted_revision: Option<i64> = row
            .try_get("", "revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let revision = match persisted_revision {
            Some(revision) => u64::try_from(revision).map_err(|_| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "tenant lifecycle revision is outside the supported range".into(),
                )
            })?,
            None => 0,
        };
        if persisted_revision.is_some() && revision == 0 {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "tenant lifecycle revision is outside the supported range".into(),
            ));
        }
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;

        Ok(ArtifactTenantLifecycleSnapshot {
            installation_id,
            tenant_id,
            enabled,
            revision,
            expected_revision: revision.max(1),
        })
    }

    /// Restores an Optional artifact's tenant intent through the same
    /// revision-CAS, idempotency, audit, and outbox path as disable.
    pub async fn enable_artifact_for_tenant(
        &self,
        request: ArtifactTenantEnableRequest,
    ) -> Result<ArtifactTenantEnableResult, ModuleInstallationError> {
        self.set_artifact_tenant_enabled(request.into())
            .await
            .map(|revision| ArtifactTenantEnableResult { revision })
    }

    async fn set_artifact_tenant_enabled(
        &self,
        request: ArtifactTenantLifecycleCommand,
    ) -> Result<u64, ModuleInstallationError> {
        let scope = ModuleInstallationScope::Tenant {
            tenant_id: request.tenant_id,
        };
        validate_lifecycle_command(
            request.installation_id,
            &scope,
            request.expected_revision,
            &request.context,
            &request.reason,
        )?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &scope).await?;
        self.lock_operator_identity(&transaction, &scope, &request.context)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if let Some(revision) =
            replay_artifact_tenant_lifecycle_operation(&transaction, &request).await?
        {
            self.commit_operator_replay(transaction, &scope, &request.context)
                .await?;
            return Ok(revision);
        }

        // Discover only the immutable, scoped installation identity before
        // admission. Eligibility can change while waiting for the slug fence.
        let slug = load_tenant_artifact_slug(
            &transaction,
            backend,
            request.installation_id,
            request.tenant_id,
        )
        .await?;
        // Platform before tenant: a platform checkpoint can affect this
        // tenant's effective selection even for a tenant-scoped change.
        let fence =
            TenantSelectionFence::lock(&transaction, backend, request.tenant_id, &slug).await?;
        // A concurrent exact request may have committed while this one
        // waited for the same fence. Consult its durable receipt before
        // checking mutable eligibility, revision or applying side effects.
        if let Some(revision) =
            replay_artifact_tenant_lifecycle_operation(&transaction, &request).await?
        {
            self.commit_operator_replay(transaction, &scope, &request.context)
                .await?;
            return Ok(revision);
        }

        // Uninstall shares the platform slug fence and removes tenant
        // intent. Re-read eligibility now, not from a pre-lock snapshot,
        // so a delayed command cannot recreate a retired selection.
        self.lock_current_operator(&transaction, &scope, &request.context)
            .await?;
        validate_optional_tenant_artifact(
            &transaction,
            backend,
            request.installation_id,
            request.tenant_id,
            &slug,
        )
        .await?;
        require_no_artifact_serving_journal_claim(&transaction, &scope, &slug).await?;
        assert_no_unresolved_governed_checkpoint(&transaction, &scope, &slug, "tenant lifecycle")
            .await?;
        let previous = fence.current(&transaction, backend).await?;

        let revision = match upsert_tenant_lifecycle_row(&transaction, backend, &request).await? {
            TenantLifecycleUpsert::Committed(revision) => revision,
            TenantLifecycleUpsert::Replayed(revision) => {
                self.ensure_operator_at_commit(&transaction, &scope, &request.context)
                    .await?;
                transaction
                    .commit()
                    .await
                    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
                return Ok(revision);
            }
        };
        fence
            .require_changed_selection(
                &transaction,
                backend,
                previous,
                self,
                request.enabled.then_some(request.installation_id),
            )
            .await?;
        advance_artifact_selection_generation(&transaction, &scope, &slug).await?;
        record_artifact_tenant_lifecycle_operation(
            &transaction,
            self.infrastructure.new_id(),
            &request,
            revision,
        )
        .await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    if request.enabled {
                        DomainEvent::ModuleArtifactTenantEnabled {
                            installation_id: request.installation_id,
                            tenant_id: request.tenant_id,
                            revision,
                        }
                    } else {
                        DomainEvent::ModuleArtifactTenantDisabled {
                            installation_id: request.installation_id,
                            tenant_id: request.tenant_id,
                            revision,
                        }
                    },
                ),
            )
            .await
            .map_err(|error| ModuleInstallationError::Outbox(error.to_string()))?;
        self.ensure_operator_at_commit(&transaction, &scope, &request.context)
            .await?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(revision)
    }
}

enum TenantLifecycleUpsert {
    Committed(u64),
    Replayed(u64),
}

fn tenant_visible_scope_clause(backend: SupportedBackend) -> String {
    format!(
        "installation.scope_kind = 'platform' OR \
         (installation.scope_kind = 'tenant' AND installation.tenant_id = {})",
        backend.placeholder(2),
    )
}

async fn load_tenant_artifact_slug(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    tenant_id: Uuid,
) -> Result<String, ModuleInstallationError> {
    let tenant_scope = tenant_visible_scope_clause(backend);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug FROM module_artifact_installations installation \
                 WHERE installation.installation_id = {} AND ({tenant_scope})",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(installation_id),
                backend.uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "artifact is unavailable in the requested tenant scope".into(),
            )
        })?;
    row.try_get("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))
}

async fn validate_optional_tenant_artifact(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    tenant_id: Uuid,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    let tenant_scope = tenant_visible_scope_clause(backend);
    let artifact = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug, installation.version, installation.payload_digest, \
                 admission.payload_digest AS admission_payload_digest, \
                 CAST(installation.descriptor AS TEXT) AS descriptor \
                 FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission \
                   ON admission.installation_id = installation.installation_id \
                 WHERE installation.installation_id = {} \
                   AND ({tenant_scope}) \
                   AND admission.status IN ('admitted', 'installed', 'active', 'inactive', 'rolled_back') \
                   AND NOT EXISTS ( \
                       SELECT 1 \
                       FROM module_artifact_uninstall_operations uninstall \
                       WHERE uninstall.installation_id = installation.installation_id \
                   )",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(installation_id), backend.uuid_value(tenant_id)],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "artifact is unavailable in the requested tenant scope".into(),
            )
        })?;
    let descriptor = decode_installed_descriptor(
        &artifact,
        "tenant lifecycle descriptor does not match its persisted identity",
    )?;
    if descriptor.module_kind != ArtifactModuleKind::Optional {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "tenant lifecycle changes are allowed only for Optional artifacts".into(),
        ));
    }
    let stored_slug: String = artifact
        .try_get("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if stored_slug != slug || descriptor.slug != slug {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "artifact identity does not match the acquired lifecycle fence".into(),
        ));
    }
    Ok(())
}

async fn upsert_tenant_lifecycle_row(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactTenantLifecycleCommand,
) -> Result<TenantLifecycleUpsert, ModuleInstallationError> {
    let existing = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision \
                 FROM module_artifact_tenant_lifecycle \
                 WHERE installation_id = {} AND tenant_id = {}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![
                backend.uuid_value(request.installation_id),
                backend.uuid_value(request.tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let enabled_sql = if request.enabled { "TRUE" } else { "FALSE" };
    if let Some(row) = existing {
        let current: i64 = row
            .try_get("", "revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if current != request.expected_revision as i64 {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "tenant lifecycle revision is stale".into(),
            ));
        }
        let next_revision = current.checked_add(1).ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "tenant lifecycle revision exceeds database range".into(),
            )
        })?;
        let next_revision = u64::try_from(next_revision).map_err(|_| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "tenant lifecycle revision is outside the supported range".into(),
            )
        })?;
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_tenant_lifecycle \
                     SET enabled = {enabled_sql}, revision = revision + 1, expected_revision = {}, \
                         actor_id = {}, trace_id = {}, correlation_id = {}, reason = {} \
                     WHERE installation_id = {} AND tenant_id = {} AND revision = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                    backend.placeholder(8),
                ),
                vec![
                    (request.expected_revision as i64).into(),
                    backend.uuid_value(request.context.actor_id),
                    request.context.trace_id.clone().into(),
                    backend.uuid_value(request.context.correlation_id),
                    request.reason.clone().into(),
                    backend.uuid_value(request.installation_id),
                    backend.uuid_value(request.tenant_id),
                    current.into(),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if updated.rows_affected() != 1 {
            if let Some(revision) =
                replay_artifact_tenant_lifecycle_operation(transaction, request).await?
            {
                return Ok(TenantLifecycleUpsert::Replayed(revision));
            }
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "tenant lifecycle became stale during update".into(),
            ));
        }
        return Ok(TenantLifecycleUpsert::Committed(next_revision));
    }

    if request.expected_revision != 1 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "new tenant lifecycle state requires expected revision 1".into(),
        ));
    }
    let insert_sql = match backend {
        SupportedBackend::Postgres => format!(
            "INSERT INTO module_artifact_tenant_lifecycle \
             (installation_id, tenant_id, enabled, revision, expected_revision, actor_id, trace_id, correlation_id, reason, updated_at) \
             VALUES ($1, $2, {enabled_sql}, 2, $3, $4, $5, $6, $7, NOW()) \
             ON CONFLICT (installation_id, tenant_id) DO NOTHING"
        ),
        SupportedBackend::Sqlite => format!(
            "INSERT INTO module_artifact_tenant_lifecycle \
             (installation_id, tenant_id, enabled, revision, expected_revision, actor_id, trace_id, correlation_id, reason, updated_at) \
             VALUES (?1, ?2, {enabled_sql}, 2, ?3, ?4, ?5, ?6, ?7, strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')) \
             ON CONFLICT (installation_id, tenant_id) DO NOTHING"
        ),
    };
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            insert_sql,
            vec![
                backend.uuid_value(request.installation_id),
                backend.uuid_value(request.tenant_id),
                (request.expected_revision as i64).into(),
                backend.uuid_value(request.context.actor_id),
                request.context.trace_id.clone().into(),
                backend.uuid_value(request.context.correlation_id),
                request.reason.clone().into(),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if inserted.rows_affected() != 1 {
        if let Some(revision) =
            replay_artifact_tenant_lifecycle_operation(transaction, request).await?
        {
            return Ok(TenantLifecycleUpsert::Replayed(revision));
        }
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "tenant lifecycle became stale during creation".into(),
        ));
    }
    // Revision 1 is the synthetic precondition of an absent row. A fresh
    // operation must consume it so a different command cannot replay that CAS.
    Ok(TenantLifecycleUpsert::Committed(2))
}

/// Replays a completed tenant-lifecycle command from its immutable receipt.
///
/// The mutable tenant-intent row retains only current state. Replays must not
/// depend on that row because a later enable or disable command may have
/// advanced it before an uncertain client retries its original request.
async fn replay_artifact_tenant_lifecycle_operation<C: ConnectionTrait>(
    connection: &C,
    request: &ArtifactTenantLifecycleCommand,
) -> Result<Option<u64>, ModuleInstallationError> {
    let backend = SupportedBackend::new(connection.get_database_backend())
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let Some(row) = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation_id, requested_enabled, expected_revision, \
                        committed_revision, actor_id, trace_id, correlation_id, reason \
                 FROM module_artifact_tenant_lifecycle_operations \
                 WHERE tenant_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![
                backend.uuid_value(request.tenant_id),
                backend.uuid_value(request.context.idempotency_key),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
    else {
        return Ok(None);
    };

    let installation_id = required_uuid_from_row(&row, "installation_id", backend)?;
    let requested_enabled = bool_from_row(&row, backend, "requested_enabled")?;
    let expected_revision: i64 = row
        .try_get("", "expected_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if installation_id != request.installation_id
        || requested_enabled != request.enabled
        || expected_revision != request.expected_revision as i64
        || required_uuid_from_row(&row, "actor_id", backend)? != request.context.actor_id
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key was already used for a different tenant lifecycle command".into(),
        ));
    }

    let committed_revision: i64 = row
        .try_get("", "committed_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let committed_revision = u64::try_from(committed_revision).map_err(|_| {
        ModuleInstallationError::AdmissionRevisionConflict(
            "tenant lifecycle receipt revision is outside the supported range".into(),
        )
    })?;
    if committed_revision == 0 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "tenant lifecycle receipt revision is invalid".into(),
        ));
    }
    Ok(Some(committed_revision))
}

async fn record_artifact_tenant_lifecycle_operation<C: ConnectionTrait>(
    connection: &C,
    operation_id: Uuid,
    request: &ArtifactTenantLifecycleCommand,
    committed_revision: u64,
) -> Result<(), ModuleInstallationError> {
    let backend = SupportedBackend::new(connection.get_database_backend())
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let values = match backend {
        SupportedBackend::Postgres => "$1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,NOW()",
        SupportedBackend::Sqlite => {
            "?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')"
        }
    };
    let recorded = connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_tenant_lifecycle_operations \
                 (operation_id, installation_id, tenant_id, requested_enabled, expected_revision, \
                  committed_revision, actor_id, trace_id, correlation_id, reason, idempotency_key, committed_at) \
                 VALUES ({values})"
            ),
            vec![
                backend.uuid_value(operation_id),
                backend.uuid_value(request.installation_id),
                backend.uuid_value(request.tenant_id),
                request.enabled.into(),
                (request.expected_revision as i64).into(),
                (committed_revision as i64).into(),
                backend.uuid_value(request.context.actor_id),
                request.context.trace_id.clone().into(),
                backend.uuid_value(request.context.correlation_id),
                request.reason.clone().into(),
                backend.uuid_value(request.context.idempotency_key),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if recorded.rows_affected() != 1 {
        return Err(ModuleInstallationError::Store(
            "tenant lifecycle operation receipt was not recorded".into(),
        ));
    }
    Ok(())
}
