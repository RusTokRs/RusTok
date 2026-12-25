use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;

use super::super::commands::{
    ArtifactDeactivationRequest, ArtifactDeactivationResult, ArtifactUninstallRequest,
    ArtifactUninstallResult,
};
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    configure_rls_scope, installation_scope_predicate, load_scoped_installation_slug,
    required_uuid_from_row, scope_kind_and_optional_tenant, validate_lifecycle_command,
    work_generation_retire_sql,
};
use super::super::locks::{
    acquire_artifact_activation_lock, advance_artifact_selection_generation,
    assert_no_unresolved_governed_checkpoint, require_no_artifact_serving_journal_claim,
};
use super::super::types::ModuleInstallationScope;
use super::SeaOrmArtifactInstallationStore;
use super::dependency_resolution::{TenantSelectionFence, require_dependents_after_change};

impl SeaOrmArtifactInstallationStore {
    /// Deactivates runtime bindings for an active selection without deleting
    /// the admitted release or its rollback/data evidence.
    pub async fn deactivate_artifact(
        &self,
        request: ArtifactDeactivationRequest,
    ) -> Result<ArtifactDeactivationResult, ModuleInstallationError> {
        validate_lifecycle_command(
            request.installation_id,
            &request.scope,
            request.expected_revision,
            &request.context,
            &request.reason,
        )?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &request.scope).await?;
        self.lock_operator_identity(&transaction, &request.scope, &request.context)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if let Some(replay) = find_deactivation_replay(&transaction, backend, &request).await? {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }

        let target_slug = load_scoped_installation_slug(
            &transaction,
            backend,
            request.installation_id,
            &request.scope,
        )
        .await?;
        let tenant_fence = match request.scope {
            ModuleInstallationScope::Tenant { tenant_id } => Some(
                TenantSelectionFence::lock(&transaction, backend, tenant_id, &target_slug).await?,
            ),
            ModuleInstallationScope::Platform => {
                acquire_artifact_activation_lock(&transaction, &request.scope, &target_slug)
                    .await?;
                None
            }
        };
        // A retry can wait behind its original transaction. Read the
        // immutable receipt before testing current admission eligibility.
        if let Some(replay) = find_deactivation_replay(&transaction, backend, &request).await? {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }
        self.lock_current_operator(&transaction, &request.scope, &request.context)
            .await?;
        let (current_slug, status, revision) = load_scoped_installation_status(
            &transaction,
            backend,
            request.installation_id,
            &request.scope,
        )
        .await?;
        if current_slug != target_slug
            || status != "active"
            || revision != request.expected_revision as i64
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "installation must be active at the expected revision before deactivation".into(),
            ));
        }
        require_no_artifact_serving_journal_claim(&transaction, &request.scope, &target_slug)
            .await?;
        assert_no_unresolved_governed_checkpoint(
            &transaction,
            &request.scope,
            &target_slug,
            "deactivation",
        )
        .await?;
        let previous = if let Some(fence) = &tenant_fence {
            fence.current(&transaction, backend).await?
        } else {
            None
        };
        let operation_id = self.infrastructure.new_id();
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_admissions SET status = 'inactive', revision = revision + 1 \
                     WHERE installation_id = {} AND revision = {} AND status = 'active'",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![backend.uuid_value(request.installation_id), revision.into()],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if updated.rows_affected() != 1 {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "installation became stale during deactivation".into(),
            ));
        }
        if let Some(fence) = &tenant_fence {
            fence
                .require_changed_selection(&transaction, backend, previous, self, None)
                .await?;
        } else {
            require_dependents_after_change(&transaction, backend, &target_slug, &request.scope)
                .await?;
        }
        record_deactivation_operation(&transaction, backend, operation_id, &request, revision)
            .await?;
        advance_artifact_selection_generation(&transaction, &request.scope, &target_slug).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactDeactivated {
                        installation_id: request.installation_id,
                        revision: request.expected_revision + 1,
                    },
                ),
            )
            .await
            .map_err(|error| ModuleInstallationError::Outbox(error.to_string()))?;
        self.ensure_operator_at_commit(&transaction, &request.scope, &request.context)
            .await?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(ArtifactDeactivationResult {
            operation_id,
            revision: request.expected_revision + 1,
        })
    }

    /// Removes one inactive scope selection that is not a direct predecessor
    /// of an active release, retaining immutable audit evidence and deferred
    /// CAS retention.
    pub async fn uninstall_artifact(
        &self,
        request: ArtifactUninstallRequest,
    ) -> Result<ArtifactUninstallResult, ModuleInstallationError> {
        validate_lifecycle_command(
            request.installation_id,
            &request.scope,
            request.expected_revision,
            &request.context,
            &request.reason,
        )?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &request.scope).await?;
        self.lock_operator_identity(&transaction, &request.scope, &request.context)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if let Some(replay) = find_uninstall_replay(&transaction, backend, &request).await? {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }

        let target_slug = load_scoped_installation_slug(
            &transaction,
            backend,
            request.installation_id,
            &request.scope,
        )
        .await?;
        // The host's transaction-bound RBAC recheck also takes the active
        // composition lock. Acquire it before any slug fence, as activation
        // and tenant intent do, rather than invert that order during uninstall.
        if self.operator_authorizer.is_some() {
            crate::SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(
                &transaction,
            )
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        }
        acquire_artifact_activation_lock(
            &transaction,
            &ModuleInstallationScope::Platform,
            &target_slug,
        )
        .await?;
        if matches!(request.scope, ModuleInstallationScope::Tenant { .. }) {
            acquire_artifact_activation_lock(&transaction, &request.scope, &target_slug).await?;
        }
        // A retry can wait behind its original transaction. Read the
        // immutable receipt before testing current admission eligibility.
        if let Some(replay) = find_uninstall_replay(&transaction, backend, &request).await? {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }
        self.lock_current_operator(&transaction, &request.scope, &request.context)
            .await?;
        let (current_slug, status, revision) = load_scoped_installation_status(
            &transaction,
            backend,
            request.installation_id,
            &request.scope,
        )
        .await?;
        if current_slug != target_slug
            || status != "inactive"
            || revision != request.expected_revision as i64
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "installation must be inactive at the expected revision before uninstall".into(),
            ));
        }
        require_no_artifact_serving_journal_claim(&transaction, &request.scope, &target_slug)
            .await?;
        assert_no_unresolved_governed_checkpoint(
            &transaction,
            &request.scope,
            &target_slug,
            "uninstall",
        )
        .await?;
        ensure_not_active_rollback_predecessor(
            &transaction,
            backend,
            request.installation_id,
            &request.scope,
        )
        .await?;
        // The target is already inactive. Retain rollback-predecessor
        // protection, but do not mistake a different active exact provider
        // of this slug for the inactive installation being removed.
        require_dependents_after_change(&transaction, backend, &target_slug, &request.scope)
            .await?;

        let operation_id = self.infrastructure.new_id();
        record_uninstall_operation(&transaction, backend, operation_id, &request, revision).await?;
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_artifact_admissions SET revision = revision + 1 \
                     WHERE installation_id = {} AND revision = {} AND status = 'inactive'",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![backend.uuid_value(request.installation_id), revision.into()],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if updated.rows_affected() != 1 {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "installation became stale during uninstall".into(),
            ));
        }
        advance_artifact_selection_generation(&transaction, &request.scope, &target_slug).await?;
        // Advance and retire the work generation and clear tenant intent in
        // the same transaction as the uninstall record: after this commit,
        // delivery admission must never admit work for the uninstalled
        // installation again.
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                work_generation_retire_sql(backend),
                vec![backend.uuid_value(request.installation_id)],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "DELETE FROM module_artifact_tenant_lifecycle WHERE installation_id = {}",
                    backend.placeholder(1),
                ),
                vec![backend.uuid_value(request.installation_id)],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactUninstalled {
                        installation_id: request.installation_id,
                        revision: request.expected_revision + 1,
                    },
                ),
            )
            .await
            .map_err(|error| ModuleInstallationError::Outbox(error.to_string()))?;
        self.ensure_operator_at_commit(&transaction, &request.scope, &request.context)
            .await?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(ArtifactUninstallResult {
            operation_id,
            revision: request.expected_revision + 1,
        })
    }
}

// An inactive predecessor is not disposable while its exact successor is
// serving. Activation, rollback and uninstall serialize on the same slug
// fence; an admission reference then also keeps the payload live for CAS GC.
async fn ensure_not_active_rollback_predecessor(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
) -> Result<(), ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let successor = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 AS present FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission \
                   ON admission.installation_id = installation.installation_id \
                 WHERE installation.previous_installation_id = {} AND {scope_predicate} \
                   AND admission.status = 'active' LIMIT 1",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(installation_id),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if successor.is_some() {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "uninstall is blocked by an active release retaining this direct rollback predecessor"
                .into(),
        ));
    }
    Ok(())
}

async fn load_scoped_installation_status(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
) -> Result<(String, String, i64), ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug, admission.status, admission.revision \
                 FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission ON admission.installation_id = installation.installation_id \
                 WHERE installation.installation_id = {} AND {scope_predicate} \
                 AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                 WHERE uninstall.installation_id = installation.installation_id)",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(installation_id),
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
    Ok((
        row.try_get("", "slug")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        row.try_get("", "status")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        row.try_get("", "revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
    ))
}

async fn find_deactivation_replay(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactDeactivationRequest,
) -> Result<Option<ArtifactDeactivationResult>, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let existing = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation.operation_id, operation.installation_id, \
                 operation.expected_revision, operation.actor_id, operation.trace_id, \
                 operation.correlation_id, operation.reason \
                 FROM module_artifact_deactivation_operations operation \
                 JOIN module_artifact_installations installation ON installation.installation_id = operation.installation_id \
                 WHERE operation.idempotency_key = {} AND {scope_predicate}",
                backend.placeholder(1),
            ),
            vec![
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
    let installation_id = required_uuid_from_row(&existing, "installation_id", backend)?;
    let expected: i64 = existing
        .try_get("", "expected_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if installation_id != request.installation_id
        || expected != request.expected_revision as i64
        || required_uuid_from_row(&existing, "actor_id", backend)? != request.context.actor_id
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key was already used for a different deactivation command".into(),
        ));
    }
    Ok(Some(ArtifactDeactivationResult {
        operation_id: required_uuid_from_row(&existing, "operation_id", backend)?,
        revision: request.expected_revision + 1,
    }))
}

async fn record_deactivation_operation(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    operation_id: Uuid,
    request: &ArtifactDeactivationRequest,
    revision: i64,
) -> Result<(), ModuleInstallationError> {
    let placeholders = match backend {
        SupportedBackend::Postgres => "$1,$2,$3,$4,$5,$6,$7,$8,NOW()",
        SupportedBackend::Sqlite => {
            "?1,?2,?3,?4,?5,?6,?7,?8,strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')"
        }
    };
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_deactivation_operations \
                 (operation_id, installation_id, expected_revision, actor_id, trace_id, correlation_id, reason, idempotency_key, committed_at) \
                 VALUES ({placeholders})"
            ),
            vec![
                backend.uuid_value(operation_id),
                backend.uuid_value(request.installation_id),
                revision.into(),
                backend.uuid_value(request.context.actor_id),
                request.context.trace_id.clone().into(),
                backend.uuid_value(request.context.correlation_id),
                request.reason.clone().into(),
                backend.uuid_value(request.context.idempotency_key),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(())
}

async fn find_uninstall_replay(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactUninstallRequest,
) -> Result<Option<ArtifactUninstallResult>, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let existing = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT uninstall.operation_id, uninstall.installation_id, \
                 uninstall.expected_revision, uninstall.actor_id, uninstall.trace_id, \
                 uninstall.correlation_id, uninstall.reason \
                 FROM module_artifact_uninstall_operations uninstall \
                 JOIN module_artifact_installations installation ON installation.installation_id = uninstall.installation_id \
                 WHERE uninstall.idempotency_key = {} AND {scope_predicate}",
                backend.placeholder(1),
            ),
            vec![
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
    let installation_id = required_uuid_from_row(&existing, "installation_id", backend)?;
    let expected: i64 = existing
        .try_get("", "expected_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if installation_id != request.installation_id
        || expected != request.expected_revision as i64
        || required_uuid_from_row(&existing, "actor_id", backend)? != request.context.actor_id
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key was already used for a different uninstall command".into(),
        ));
    }
    Ok(Some(ArtifactUninstallResult {
        operation_id: required_uuid_from_row(&existing, "operation_id", backend)?,
        revision: request.expected_revision + 1,
    }))
}

async fn record_uninstall_operation(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    operation_id: Uuid,
    request: &ArtifactUninstallRequest,
    revision: i64,
) -> Result<(), ModuleInstallationError> {
    let placeholders = match backend {
        SupportedBackend::Postgres => "$1,$2,$3,$4,$5,$6,$7,$8,NOW()",
        SupportedBackend::Sqlite => {
            "?1,?2,?3,?4,?5,?6,?7,?8,strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')"
        }
    };
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_uninstall_operations \
                 (operation_id, installation_id, expected_revision, actor_id, trace_id, correlation_id, reason, idempotency_key, committed_at) \
                 VALUES ({placeholders})"
            ),
            vec![
                backend.uuid_value(operation_id),
                backend.uuid_value(request.installation_id),
                revision.into(),
                backend.uuid_value(request.context.actor_id),
                request.context.trace_id.clone().into(),
                backend.uuid_value(request.context.correlation_id),
                request.reason.clone().into(),
                backend.uuid_value(request.context.idempotency_key),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(())
}
