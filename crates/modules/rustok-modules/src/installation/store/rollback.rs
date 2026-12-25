use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::{
    ModuleTransitionCoordinator, ModuleTransitionState, RetentionHoldStore,
    TransitionCheckpointStore,
};

use super::super::commands::{
    ArtifactMigrationRollbackMode, ArtifactRollbackRequest, ArtifactRollbackResult,
    TransitionRollbackRequest,
};
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    bool_from_row, configure_rls_scope, decode_installed_descriptor, installation_scope_predicate,
    optional_uuid_from_row, positive_revision, require_activation_permission_registration,
    required_uuid_from_row, scope_kind_and_optional_tenant, validate_lifecycle_command,
};
use super::super::locks::{
    advance_artifact_selection_generation, assert_no_other_unresolved_governed_checkpoint,
};
use super::super::types::ArtifactPermissionRegistrationStatus;
use super::super::ui_resources::assert_artifact_ui_contributions_available;
use super::SeaOrmArtifactInstallationStore;
use super::dependency_resolution::ServingDependencyFence;

struct RollbackSourceFacts {
    slug: String,
    target_installation_id: Uuid,
    migration_rollback_mode: ArtifactMigrationRollbackMode,
}

#[derive(Clone, Copy)]
struct TransitionRollbackSelector {
    operation_id: Uuid,
    expected_checkpoint_revision: Option<u64>,
}

struct RollbackTargetFacts {
    expected_revision: i64,
    permission_registration: ArtifactPermissionRegistrationStatus,
}

impl SeaOrmArtifactInstallationStore {
    /// Applies the durable selection half of a rollback. Runtime activation is
    /// deliberately downstream of this transaction.
    pub async fn rollback_artifact(
        &self,
        request: ArtifactRollbackRequest,
    ) -> Result<ArtifactRollbackResult, ModuleInstallationError> {
        validate_lifecycle_command(
            request.installation_id,
            &request.scope,
            request.expected_revision,
            &request.context,
            &request.reason,
        )?;
        if request.target_capability_grant_revision == 0 {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "rollback requires a positive target capability-grant revision".into(),
            ));
        }
        let expected_revision = i64::try_from(request.expected_revision).map_err(|_| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "rollback revision exceeds database range".into(),
            )
        })?;
        let target_capability_grant_revision =
            i64::try_from(request.target_capability_grant_revision).map_err(|_| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "capability grant revision exceeds database range".into(),
                )
            })?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &request.scope).await?;
        self.lock_operator_identity(&transaction, &request.scope, &request.context)
            .await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if let Some(replay) = find_rollback_replay(
            &transaction,
            backend,
            &request,
            expected_revision,
            target_capability_grant_revision,
        )
        .await?
        {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }

        // The pre-fence predecessor pointer is only a lock-set hint.
        // Resolve its current identity and migration facts after locking.
        let (source_slug, predecessor_id) =
            load_rollback_selection_target(&transaction, backend, &request).await?;
        let selection =
            ServingDependencyFence::lock(&transaction, backend, predecessor_id, &request.scope)
                .await?;
        if let Some(replay) = find_rollback_replay(
            &transaction,
            backend,
            &request,
            expected_revision,
            target_capability_grant_revision,
        )
        .await?
        {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }
        if selection.slug != source_slug {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "rollback predecessor is not in the source module's scope and slug".into(),
            ));
        }
        self.commit_locked_rollback(transaction, backend, request, selection, None)
            .await
    }

    async fn commit_locked_rollback(
        &self,
        transaction: DatabaseTransaction,
        backend: SupportedBackend,
        request: ArtifactRollbackRequest,
        selection: ServingDependencyFence,
        transition_selector: Option<TransitionRollbackSelector>,
    ) -> Result<ArtifactRollbackResult, ModuleInstallationError> {
        validate_lifecycle_command(
            request.installation_id,
            &request.scope,
            request.expected_revision,
            &request.context,
            &request.reason,
        )?;
        let expected_revision = request.expected_revision as i64;
        let target_capability_grant_revision =
            i64::try_from(request.target_capability_grant_revision).map_err(|_| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "capability grant revision exceeds database range".into(),
                )
            })?;
        self.lock_current_operator(&transaction, &request.scope, &request.context)
            .await?;
        let source_facts = load_rollback_source(
            &transaction,
            backend,
            &request,
            expected_revision,
            &selection.slug,
        )
        .await?;
        if source_facts.target_installation_id != selection.installation_id {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "rollback predecessor changed while acquiring the dependency fence".into(),
            ));
        }
        let target_facts =
            load_and_validate_rollback_target(&transaction, backend, &request, &source_facts)
                .await?;
        selection
            .require_current(&transaction, self.current_serving_policy()?)
            .await?;
        let source_revision = expected_revision.checked_add(1).ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "rollback source revision exceeds database range".into(),
            )
        })?;
        let target_revision = target_facts
            .expected_revision
            .checked_add(1)
            .ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "rollback target revision exceeds database range".into(),
                )
            })?;

        let (transition_operation_id, transition) = prepare_rollback_transition(
            &transaction,
            backend,
            &request,
            &source_facts,
            transition_selector,
        )
        .await?;
        let operation_id = self.infrastructure.new_id();
        commit_rollback_rows(
            &transaction,
            backend,
            operation_id,
            &request,
            &source_facts,
            &target_facts,
            expected_revision,
            target_capability_grant_revision,
            source_revision,
            target_revision,
            transition_operation_id,
            transition_selector.map(|selector| selector.operation_id),
            transition.as_ref(),
        )
        .await?;
        advance_artifact_selection_generation(&transaction, &request.scope, &source_facts.slug)
            .await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactRolledBack {
                        installation_id: request.installation_id,
                        target_installation_id: source_facts.target_installation_id,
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
        Ok(ArtifactRollbackResult {
            operation_id,
            source_installation_id: request.installation_id,
            target_installation_id: source_facts.target_installation_id,
            source_revision: positive_revision(source_revision, "rollback source")?,
            target_revision: positive_revision(target_revision, "rollback target")?,
        })
    }

    /// Rolls back exactly the named active activation transition. Its durable
    /// receipt is independent of later serving state and is scoped to the
    /// original operation identity.
    pub async fn rollback_transition_operation(
        &self,
        request: TransitionRollbackRequest,
    ) -> Result<ArtifactRollbackResult, ModuleInstallationError> {
        // Validate the command context before looking up any scoped facts.
        validate_lifecycle_command(
            request.operation_id,
            &request.scope,
            request.expected_checkpoint_revision.unwrap_or(1),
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
        if let Some(replay) =
            find_transition_rollback_replay(&transaction, backend, &request).await?
        {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }

        let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
        let scope_predicate = installation_scope_predicate(backend, 2, 3);
        let activation = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT operation.installation_id, operation.predecessor_installation_id, \
                            installation.slug \
                     FROM module_artifact_activation_operations operation \
                     JOIN module_artifact_installations installation \
                       ON installation.installation_id = operation.installation_id \
                     WHERE operation.operation_id = {} AND {scope_predicate}",
                    backend.placeholder(1),
                ),
                vec![
                    backend.uuid_value(request.operation_id),
                    scope_kind.into(),
                    backend.optional_uuid_value(tenant_id),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
            .ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "transition activation operation not found in the requested scope".into(),
                )
            })?;
        let installation_id = required_uuid_from_row(&activation, "installation_id", backend)?;
        let predecessor_installation_id =
            optional_uuid_from_row(&activation, "predecessor_installation_id", backend)?
                .ok_or_else(|| {
                    ModuleInstallationError::AdmissionRevisionConflict(
                        "transition has no retained direct predecessor to rollback to".into(),
                    )
                })?;
        let slug: String = activation
            .try_get("", "slug")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let selection = ServingDependencyFence::lock(
            &transaction,
            backend,
            predecessor_installation_id,
            &request.scope,
        )
        .await?;
        if let Some(replay) =
            find_transition_rollback_replay(&transaction, backend, &request).await?
        {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }

        if selection.slug != slug {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "transition rollback target is not in the source module's scope and slug".into(),
            ));
        }

        // All mutable authorization terms are resolved after the shared
        // serving fence, in the same RLS-scoped transaction as the write.
        let current = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT admission.revision, predecessor.capability_grant_revision \
                     FROM module_artifact_admissions admission \
                     JOIN module_artifact_installations installation \
                       ON installation.installation_id = admission.installation_id \
                     JOIN module_artifact_installations predecessor \
                       ON predecessor.installation_id = installation.previous_installation_id \
                     WHERE admission.installation_id = {} AND {scope_predicate} \
                       AND admission.status = 'active' AND predecessor.installation_id = {}",
                    backend.placeholder(1),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(installation_id),
                    scope_kind.into(),
                    backend.optional_uuid_value(tenant_id),
                    backend.uuid_value(predecessor_installation_id),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
            .ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "rollback candidate is no longer active with the named predecessor".into(),
                )
            })?;
        let expected_revision = positive_revision(
            current
                .try_get("", "revision")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
            "candidate admission",
        )?;
        let target_capability_grant_revision = positive_revision(
            current
                .try_get("", "capability_grant_revision")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
            "rollback predecessor capability grant",
        )?;
        let operation_id = request.operation_id;
        self.commit_locked_rollback(
            transaction,
            backend,
            ArtifactRollbackRequest {
                installation_id,
                scope: request.scope,
                expected_revision,
                context: request.context,
                reason: request.reason.trim().to_string(),
                target_capability_grant_revision,
            },
            selection,
            Some(TransitionRollbackSelector {
                operation_id,
                expected_checkpoint_revision: request.expected_checkpoint_revision,
            }),
        )
        .await
    }
}

async fn find_rollback_replay(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactRollbackRequest,
    expected_revision: i64,
    target_capability_grant_revision: i64,
) -> Result<Option<ArtifactRollbackResult>, ModuleInstallationError> {
    let existing = load_rollback_receipt(
        transaction,
        backend,
        &request.scope,
        request.context.idempotency_key,
    )
    .await?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let installation_id = required_uuid_from_row(&existing, "installation_id", backend)?;
    let stored_expected_revision: i64 = existing
        .try_get("", "expected_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let stored_grant_revision: Option<i64> = existing
        .try_get("", "target_capability_grant_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if installation_id != request.installation_id
        || stored_expected_revision != expected_revision
        || stored_grant_revision != Some(target_capability_grant_revision)
        || required_uuid_from_row(&existing, "actor_id", backend)? != request.context.actor_id
        || optional_uuid_from_row(&existing, "requested_activation_operation_id", backend)?
            .is_some()
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key was already used for a different rollback command".into(),
        ));
    }
    decode_rollback_receipt(&existing, backend).map(Some)
}

async fn find_transition_rollback_replay(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &TransitionRollbackRequest,
) -> Result<Option<ArtifactRollbackResult>, ModuleInstallationError> {
    let Some(existing) = load_rollback_receipt(
        transaction,
        backend,
        &request.scope,
        request.context.idempotency_key,
    )
    .await?
    else {
        return Ok(None);
    };
    if optional_uuid_from_row(&existing, "requested_activation_operation_id", backend)?
        != Some(request.operation_id)
        || required_uuid_from_row(&existing, "actor_id", backend)? != request.context.actor_id
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key was already used for a different rollback command".into(),
        ));
    }
    // The rollback and terminal checkpoint commit together. The retained,
    // immutable terminal checkpoint is the exact successor of the revision
    // this operation reviewed. Do not compare against current serving state.
    let checkpoint = TransitionCheckpointStore::load_checkpoint(transaction, request.operation_id)
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let (_, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let matches_checkpoint = match (request.expected_checkpoint_revision, checkpoint) {
        (None, None) => true,
        (Some(expected), Some(checkpoint)) => {
            checkpoint.tenant_id == tenant_id
                && matches!(
                    checkpoint.state,
                    ModuleTransitionState::RecoveredToPredecessor { .. }
                )
                && expected.checked_add(1) == Some(checkpoint.revision)
        }
        _ => false,
    };
    if !matches_checkpoint {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key does not match the reviewed rollback checkpoint revision".into(),
        ));
    }
    decode_rollback_receipt(&existing, backend).map(Some)
}

async fn load_rollback_receipt(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    scope: &super::super::types::ModuleInstallationScope,
    idempotency_key: Uuid,
) -> Result<Option<sea_orm::QueryResult>, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation.operation_id, operation.installation_id, \
                 operation.target_installation_id, operation.expected_revision, \
                 operation.actor_id, operation.trace_id, operation.correlation_id, operation.reason, \
                 operation.target_capability_grant_revision, \
                 operation.migration_rollback_mode, operation.source_revision, \
                 operation.target_revision, operation.requested_activation_operation_id \
                 FROM module_artifact_rollback_operations operation \
                 JOIN module_artifact_installations installation \
                   ON installation.installation_id = operation.installation_id \
                 WHERE operation.idempotency_key = {} AND {scope_predicate}",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(idempotency_key),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))
}

fn decode_rollback_receipt(
    existing: &sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<ArtifactRollbackResult, ModuleInstallationError> {
    let installation_id = required_uuid_from_row(existing, "installation_id", backend)?;
    let target_installation_id =
        required_uuid_from_row(existing, "target_installation_id", backend)?;
    let source_revision: Option<i64> = existing
        .try_get("", "source_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let target_revision: Option<i64> = existing
        .try_get("", "target_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let source_revision = source_revision.ok_or_else(|| {
        ModuleInstallationError::AdmissionRevisionConflict(
            "rollback idempotency record lacks an immutable response fingerprint".into(),
        )
    })?;
    let target_revision = target_revision.ok_or_else(|| {
        ModuleInstallationError::AdmissionRevisionConflict(
            "rollback idempotency record lacks an immutable response fingerprint".into(),
        )
    })?;
    Ok(ArtifactRollbackResult {
        operation_id: required_uuid_from_row(existing, "operation_id", backend)?,
        source_installation_id: installation_id,
        target_installation_id,
        source_revision: positive_revision(source_revision, "rollback source receipt")?,
        target_revision: positive_revision(target_revision, "rollback target receipt")?,
    })
}

async fn load_rollback_selection_target(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactRollbackRequest,
) -> Result<(String, Uuid), ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug, installation.previous_installation_id FROM module_artifact_installations installation \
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
                "rollback source is unavailable in the requested scope".into(),
            )
        })?;
    let slug = row
        .try_get("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let predecessor = optional_uuid_from_row(&row, "previous_installation_id", backend)?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "rollback predecessor is unavailable".into(),
            )
        })?;
    Ok((slug, predecessor))
}

async fn load_rollback_source(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactRollbackRequest,
    expected_revision: i64,
    fenced_slug: &str,
) -> Result<RollbackSourceFacts, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.previous_installation_id, \
                 installation.has_irreversible_migration, installation.slug, \
                 admission.status, admission.revision \
                 FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission \
                   ON admission.installation_id = installation.installation_id \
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
                "rollback predecessor is unavailable".into(),
            )
        })?;
    let source_slug: String = row
        .try_get("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let source_status: String = row
        .try_get("", "status")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let source_current_revision: i64 = row
        .try_get("", "revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if source_slug != fenced_slug
        || source_status != "active"
        || source_current_revision != expected_revision
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback source must be active at the expected revision".into(),
        ));
    }
    let target_installation_id = optional_uuid_from_row(&row, "previous_installation_id", backend)?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "rollback predecessor is unavailable".into(),
            )
        })?;
    let has_irreversible_migration = bool_from_row(&row, backend, "has_irreversible_migration")?;
    let migration_rollback_mode = if has_irreversible_migration {
        ArtifactMigrationRollbackMode::Prohibited
    } else {
        ArtifactMigrationRollbackMode::Reversible
    };
    if migration_rollback_mode == ArtifactMigrationRollbackMode::Prohibited {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback is prohibited by the recorded data-migration policy".into(),
        ));
    }
    Ok(RollbackSourceFacts {
        slug: source_slug,
        target_installation_id,
        migration_rollback_mode,
    })
}

async fn load_and_validate_rollback_target(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactRollbackRequest,
    source_facts: &RollbackSourceFacts,
) -> Result<RollbackTargetFacts, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT admission.revision, admission.status, installation.slug, installation.version, \
                 installation.payload_digest, admission.payload_digest AS admission_payload_digest, \
                 installation.capability_grant_revision, \
                 CAST(installation.descriptor AS TEXT) AS descriptor \
                 FROM module_artifact_admissions admission \
                 JOIN module_artifact_installations installation \
                   ON installation.installation_id = admission.installation_id \
                 WHERE admission.installation_id = {} AND {scope_predicate} \
                   AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                                   WHERE uninstall.installation_id = installation.installation_id)",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(source_facts.target_installation_id),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "rollback predecessor admission is unavailable".into(),
            )
        })?;
    let expected_revision: i64 = row
        .try_get("", "revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let target_status: String = row
        .try_get("", "status")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let target_slug: String = row
        .try_get("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if target_slug != source_facts.slug
        || !matches!(
            target_status.as_str(),
            "admitted" | "installed" | "inactive" | "rolled_back"
        )
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback predecessor is not an eligible scoped release".into(),
        ));
    }
    positive_revision(expected_revision, "rollback predecessor")?;
    let grant_revision: i64 = row
        .try_get("", "capability_grant_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if positive_revision(grant_revision, "rollback predecessor capability grant")?
        != request.target_capability_grant_revision
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback predecessor capability grant revision is stale".into(),
        ));
    }
    let target_descriptor = decode_installed_descriptor(
        &row,
        "rollback predecessor descriptor does not match its persisted identity",
    )?;
    if target_descriptor.slug != source_facts.slug {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback predecessor descriptor does not match the acquired serving fence".into(),
        ));
    }
    let permission_registration = require_activation_permission_registration(
        transaction,
        backend,
        source_facts.target_installation_id,
        &request.scope,
        &target_descriptor,
    )
    .await?;
    assert_artifact_ui_contributions_available(
        transaction,
        &request.scope,
        &target_slug,
        &target_descriptor,
    )
    .await?;
    Ok(RollbackTargetFacts {
        expected_revision,
        permission_registration,
    })
}

async fn prepare_rollback_transition(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactRollbackRequest,
    source_facts: &RollbackSourceFacts,
    transition_selector: Option<TransitionRollbackSelector>,
) -> Result<(Uuid, Option<ModuleTransitionCoordinator>), ModuleInstallationError> {
    let (_, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let transition_row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation_id, predecessor_installation_id, installation_revision \
                 FROM module_artifact_activation_operations \
                 WHERE installation_id = {} ORDER BY installation_revision DESC, operation_id DESC LIMIT 1",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(request.installation_id)],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "rollback source has no durable activation transition".into(),
            )
        })?;
    let transition_operation_id = required_uuid_from_row(&transition_row, "operation_id", backend)?;
    if let Some(selector) = transition_selector {
        if selector.operation_id != transition_operation_id {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "rollback activation operation is stale".into(),
            ));
        }
        let activation_revision: i64 = transition_row
            .try_get("", "installation_revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        // A later rollback can restore this installation without creating an
        // activation receipt. Its old activation ID must not authorize that
        // new serving incarnation either.
        let restored_later = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT 1 AS present FROM module_artifact_rollback_operations \
                     WHERE target_installation_id = {} AND target_revision > {} LIMIT 1",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(request.installation_id),
                    activation_revision.into(),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if restored_later.is_some() {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "rollback activation operation was superseded by a recovery".into(),
            ));
        }
    }
    assert_no_other_unresolved_governed_checkpoint(
        transaction,
        &request.scope,
        &source_facts.slug,
        "rollback",
        Some(transition_operation_id),
    )
    .await?;
    let recorded_predecessor =
        optional_uuid_from_row(&transition_row, "predecessor_installation_id", backend)?;
    if recorded_predecessor != Some(source_facts.target_installation_id) {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback target does not match the activation transition predecessor".into(),
        ));
    }
    let transition_checkpoint =
        TransitionCheckpointStore::load_checkpoint(transaction, transition_operation_id)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if let Some(selector) = transition_selector {
        if selector.expected_checkpoint_revision
            != transition_checkpoint
                .as_ref()
                .map(|checkpoint| checkpoint.revision)
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "rollback checkpoint changed; refresh and review its current revision".into(),
            ));
        }
        if transition_checkpoint.as_ref().is_some_and(|checkpoint| {
            !matches!(
                checkpoint.state,
                ModuleTransitionState::Observing { .. }
                    | ModuleTransitionState::InterventionRequired { .. }
            )
        }) {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "rollback checkpoint is not awaiting observation or intervention".into(),
            ));
        }
    }
    let transition = match transition_checkpoint {
        Some(transition_checkpoint) => {
            if transition_checkpoint.module_slug != source_facts.slug
                || transition_checkpoint.tenant_id != tenant_id
            {
                return Err(ModuleInstallationError::AdmissionRevisionConflict(
                    "rollback transition checkpoint scope does not match the source installation"
                        .into(),
                ));
            }
            let mut transition = ModuleTransitionCoordinator::new(transition_checkpoint);
            transition
                .record_predecessor_recovery(request.reason.clone())
                .map_err(|error| {
                    ModuleInstallationError::AdmissionRevisionConflict(error.to_string())
                })?;
            Some(transition)
        }
        None => None,
    };
    Ok((transition_operation_id, transition))
}

#[allow(clippy::too_many_arguments)]
async fn commit_rollback_rows(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    operation_id: Uuid,
    request: &ArtifactRollbackRequest,
    source_facts: &RollbackSourceFacts,
    target_facts: &RollbackTargetFacts,
    expected_revision: i64,
    target_capability_grant_revision: i64,
    source_revision: i64,
    target_revision: i64,
    transition_operation_id: Uuid,
    requested_activation_operation_id: Option<Uuid>,
    transition: Option<&ModuleTransitionCoordinator>,
) -> Result<(), ModuleInstallationError> {
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            match backend {
                SupportedBackend::Postgres => {
                    "INSERT INTO module_artifact_rollback_operations (operation_id, installation_id, target_installation_id, expected_revision, actor_id, trace_id, correlation_id, reason, idempotency_key, target_capability_grant_revision, migration_rollback_mode, source_revision, target_revision, requested_activation_operation_id, committed_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,NOW())"
                }
                SupportedBackend::Sqlite => {
                    "INSERT INTO module_artifact_rollback_operations (operation_id, installation_id, target_installation_id, expected_revision, actor_id, trace_id, correlation_id, reason, idempotency_key, target_capability_grant_revision, migration_rollback_mode, source_revision, target_revision, requested_activation_operation_id, committed_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'))"
                }
            }
            .to_string(),
            vec![
                backend.uuid_value(operation_id),
                backend.uuid_value(request.installation_id),
                backend.uuid_value(source_facts.target_installation_id),
                expected_revision.into(),
                backend.uuid_value(request.context.actor_id),
                request.context.trace_id.clone().into(),
                backend.uuid_value(request.context.correlation_id),
                request.reason.clone().into(),
                backend.uuid_value(request.context.idempotency_key),
                target_capability_grant_revision.into(),
                source_facts.migration_rollback_mode.as_str().into(),
                source_revision.into(),
                target_revision.into(),
                backend.optional_uuid_value(requested_activation_operation_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let source = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_admissions SET status = 'rolled_back', revision = revision + 1 WHERE installation_id = {} AND revision = {} AND status = 'active'",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![backend.uuid_value(request.installation_id), expected_revision.into()],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if source.rows_affected() != 1 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback source is missing or stale".into(),
        ));
    }
    let target = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_admissions SET status = 'active', revision = revision + 1 WHERE installation_id = {} AND revision = {} AND status IN ('admitted', 'installed', 'inactive', 'rolled_back') AND permission_registration_status = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(source_facts.target_installation_id),
                target_facts.expected_revision.into(),
                target_facts.permission_registration.as_str().into(),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if target.rows_affected() != 1 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "rollback predecessor is not activatable".into(),
        ));
    }
    // Rollback selects code; it does not restore or create grant authority.
    // The target revision was checked under the serving fence and is recorded
    // in the receipt without rewriting the installation or sandbox policy.
    if let Some(transition) = transition {
        TransitionCheckpointStore::save_checkpoint(transaction, transition.checkpoint())
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    }
    RetentionHoldStore::release_holds_for_operation(transaction, transition_operation_id)
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(())
}
