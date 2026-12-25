use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::{
    ModuleArtifactDescriptor, ModuleTransitionCoordinator, ModuleTransitionState,
    RetentionHoldKind, RetentionHoldLedger, RetentionHoldRecord, RetentionHoldStore,
    RetentionTarget, SeaOrmSecurityEpochStore, SecurityEpochRegistry, TransitionCheckpointStore,
};

use super::super::commands::{
    ArtifactActivationRequest, ArtifactActivationResult, GovernedArtifactActivation,
};
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    configure_rls_scope, decode_installed_descriptor, installation_scope_predicate,
    optional_uuid_from_row, positive_revision, require_activation_permission_registration,
    required_uuid_from_row, scope_kind_and_optional_tenant, validate_lifecycle_command,
};
use super::super::locks::{
    active_predecessor_installation, advance_artifact_selection_generation,
    assert_no_other_unresolved_governed_checkpoint, assert_no_unresolved_governed_checkpoint,
};
use super::super::types::{ArtifactPermissionRegistrationStatus, ModuleInstallationScope};
use super::super::ui_resources::assert_artifact_ui_contributions_available;
use super::SeaOrmArtifactInstallationStore;
use super::dependency_resolution::ServingDependencyFence;

struct LoadedActivationCandidate {
    slug: String,
    registry: String,
    repository: String,
    data_owner_id: Uuid,
    settings_instance_id: Uuid,
    namespace_instance_id: Option<Uuid>,
    secret_instance_id: Option<Uuid>,
    descriptor: ModuleArtifactDescriptor,
    status: String,
    revision: i64,
}

struct PredecessorContinuity {
    revision: i64,
    data_owner_id: Uuid,
    settings_instance_id: Uuid,
    namespace_instance_id: Option<Uuid>,
    secret_instance_id: Option<Uuid>,
    payload_digest: String,
    manifest_digest: String,
}

impl SeaOrmArtifactInstallationStore {
    /// Atomically selects this installation as the scoped serving release and
    /// freezes the exact previously active installation for direct rollback.
    ///
    /// A plain activation is fenced by any unresolved governed transition
    /// for the same slug and scope (or a platform-scope transition for a
    /// tenant request): the governed saga owns the selection until its
    /// checkpoint resolves.
    pub async fn activate_artifact(
        &self,
        request: ArtifactActivationRequest,
    ) -> Result<ArtifactActivationResult, ModuleInstallationError> {
        self.activate_artifact_inner(request, None).await
    }

    /// Recheck current authority and recover only this exact committed request.
    /// Used by governed resume before mutable policy/readiness checks.
    pub(crate) async fn authorized_activation_replay(
        &self,
        request: &ArtifactActivationRequest,
    ) -> Result<Option<ArtifactActivationResult>, ModuleInstallationError> {
        validate_lifecycle_command(
            request.installation_id,
            &request.scope,
            request.expected_revision,
            &request.context,
            &request.reason,
        )?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&tx, &request.scope).await?;
        self.lock_operator_identity(&tx, &request.scope, &request.context)
            .await?;
        let backend = SupportedBackend::new(tx.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let replay = find_activation_replay(&tx, backend, request, None).await?;
        self.commit_operator_replay(tx, &request.scope, &request.context)
            .await?;
        Ok(replay)
    }

    /// Reject stale approval before staging a governed transition. This is
    /// only preflight; the serving transaction repeats all fences.
    pub(crate) async fn check_authorized_activation(
        &self,
        request: &ArtifactActivationRequest,
    ) -> Result<(), ModuleInstallationError> {
        validate_lifecycle_command(
            request.installation_id,
            &request.scope,
            request.expected_revision,
            &request.context,
            &request.reason,
        )?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&tx, &request.scope).await?;
        self.lock_operator_identity(&tx, &request.scope, &request.context)
            .await?;
        let backend = SupportedBackend::new(tx.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let selection =
            ServingDependencyFence::lock(&tx, backend, request.installation_id, &request.scope)
                .await?;
        self.lock_current_operator(&tx, &request.scope, &request.context)
            .await?;
        let candidate = load_activation_candidate(&tx, backend, request).await?;
        if candidate.slug != selection.slug
            || candidate.revision != request.expected_revision as i64
            || !matches!(
                candidate.status.as_str(),
                "admitted" | "installed" | "inactive"
            )
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "activation requires an eligible installation at the expected revision".into(),
            ));
        }
        require_activation_permission_registration(
            &tx,
            backend,
            request.installation_id,
            &request.scope,
            &candidate.descriptor,
        )
        .await?;
        selection
            .require_current(&tx, self.current_serving_policy()?)
            .await?;
        self.ensure_operator_at_commit(&tx, &request.scope, &request.context)
            .await?;
        tx.commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))
    }

    /// Governed form of [`Self::activate_artifact`]: the selection change,
    /// predecessor retention holds, and the checkpoint's
    /// `PreStaging -> Observing` advance commit in one transaction under
    /// the checkpoint's operation identity.
    pub(crate) async fn activate_artifact_governed(
        &self,
        request: ArtifactActivationRequest,
        governed: GovernedArtifactActivation,
    ) -> Result<ArtifactActivationResult, ModuleInstallationError> {
        self.activate_artifact_inner(request, Some(governed)).await
    }

    async fn activate_artifact_inner(
        &self,
        request: ArtifactActivationRequest,
        governed: Option<GovernedArtifactActivation>,
    ) -> Result<ArtifactActivationResult, ModuleInstallationError> {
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
        if let Some(replay) =
            find_activation_replay(&transaction, backend, &request, governed.as_ref()).await?
        {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }

        let selection = ServingDependencyFence::lock(
            &transaction,
            backend,
            request.installation_id,
            &request.scope,
        )
        .await?;
        // The first caller may have committed while this request waited for
        // the fence. Replay its immutable result before any mutable checks.
        if let Some(replay) =
            find_activation_replay(&transaction, backend, &request, governed.as_ref()).await?
        {
            self.commit_operator_replay(transaction, &request.scope, &request.context)
                .await?;
            return Ok(replay);
        }

        self.lock_current_operator(&transaction, &request.scope, &request.context)
            .await?;
        let candidate = load_activation_candidate(&transaction, backend, &request).await?;
        if candidate.slug != selection.slug {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "activation installation identity changed while acquiring the serving fence".into(),
            ));
        }
        let permission_registration = require_activation_permission_registration(
            &transaction,
            backend,
            request.installation_id,
            &request.scope,
            &candidate.descriptor,
        )
        .await?;
        // A governed activation retains the epoch from before the first
        // serving-domain write through the selection/checkpoint commit.
        let governed_security_registry = if governed.is_some() {
            Some(
                SeaOrmSecurityEpochStore::load_registry_for_commit(&transaction)
                    .await
                    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
            )
        } else {
            None
        };
        assert_artifact_ui_contributions_available(
            &transaction,
            &request.scope,
            &candidate.slug,
            &candidate.descriptor,
        )
        .await?;
        if candidate.revision != request.expected_revision as i64
            || !matches!(
                candidate.status.as_str(),
                "admitted" | "installed" | "inactive"
            )
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "activation requires an eligible installation at the expected revision".into(),
            ));
        }

        selection
            .require_current(&transaction, self.current_serving_policy()?)
            .await?;
        let predecessor_installation_id =
            active_predecessor_installation(&transaction, &request.scope, &candidate.slug, backend)
                .await?;
        let predecessor_state = match predecessor_installation_id {
            Some(predecessor_id) => Some(
                deprecate_active_predecessor(&transaction, backend, predecessor_id, &candidate)
                    .await?,
            ),
            None => None,
        };
        let predecessor_revision = predecessor_state.as_ref().map(|state| state.revision);
        let predecessor_digest = predecessor_state
            .as_ref()
            .map(|state| state.payload_digest.clone());
        let predecessor_manifest_digest = predecessor_state
            .as_ref()
            .map(|state| state.manifest_digest.clone());

        apply_governed_activation_fence(
            &transaction,
            &request.scope,
            &candidate.slug,
            &candidate.descriptor.artifact_digest,
            predecessor_digest.as_ref(),
            predecessor_manifest_digest.as_ref(),
            governed.as_ref(),
            governed_security_registry.as_ref(),
        )
        .await?;

        let operation_id = governed
            .as_ref()
            .map(|governed| governed.operation_id)
            .unwrap_or_else(|| self.infrastructure.new_id());
        let installation_revision = candidate.revision.checked_add(1).ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "activation revision exceeds database range".into(),
            )
        })?;
        commit_activation_rows(
            &transaction,
            backend,
            &request,
            &candidate,
            predecessor_installation_id,
            predecessor_state.as_ref(),
            permission_registration,
            operation_id,
            installation_revision,
        )
        .await?;
        advance_artifact_selection_generation(&transaction, &request.scope, &candidate.slug)
            .await?;
        let positive_installation_revision =
            positive_revision(installation_revision, "activation")?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactActivated {
                        installation_id: request.installation_id,
                        predecessor_installation_id,
                        revision: positive_installation_revision,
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
        Ok(ArtifactActivationResult {
            operation_id,
            predecessor_installation_id,
            installation_revision: positive_installation_revision,
            predecessor_revision: predecessor_revision
                .map(|revision| positive_revision(revision, "activation predecessor"))
                .transpose()?,
        })
    }
}

async fn find_activation_replay(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactActivationRequest,
    governed: Option<&GovernedArtifactActivation>,
) -> Result<Option<ArtifactActivationResult>, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let existing = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation.operation_id, operation.installation_id, \
                 operation.predecessor_installation_id, operation.expected_revision, \
                 operation.installation_revision, operation.predecessor_revision, \
                 operation.actor_id, operation.trace_id, operation.correlation_id, operation.reason \
                 FROM module_artifact_activation_operations operation \
                 JOIN module_artifact_installations installation \
                   ON installation.installation_id = operation.installation_id \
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
    let expected_revision: i64 = existing
        .try_get("", "expected_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if installation_id != request.installation_id
        || expected_revision != request.expected_revision as i64
        || required_uuid_from_row(&existing, "actor_id", backend)? != request.context.actor_id
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "idempotency key was already used for a different activation command".into(),
        ));
    }
    let installation_revision: i64 = existing
        .try_get("", "installation_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let predecessor_revision: Option<i64> = existing
        .try_get("", "predecessor_revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let replay = ArtifactActivationResult {
        operation_id: required_uuid_from_row(&existing, "operation_id", backend)?,
        predecessor_installation_id: optional_uuid_from_row(
            &existing,
            "predecessor_installation_id",
            backend,
        )?,
        installation_revision: positive_revision(installation_revision, "activation")?,
        predecessor_revision: predecessor_revision
            .map(|revision| positive_revision(revision, "activation predecessor"))
            .transpose()?,
    };
    // A governed activation may only replay its own checkpoint operation.
    if let Some(governed) = governed
        && replay.operation_id != governed.operation_id
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "activation idempotency key replayed a different operation than the governed transition checkpoint".into(),
        ));
    }
    Ok(Some(replay))
}

async fn load_activation_candidate(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactActivationRequest,
) -> Result<LoadedActivationCandidate, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let candidate = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug, installation.version, installation.payload_digest, \
                 admission.payload_digest AS admission_payload_digest, \
                 installation.registry, installation.repository, installation.data_owner_id, installation.settings_instance_id, \
                 installation.namespace_instance_id, installation.secret_instance_id, \
                 CAST(installation.descriptor AS TEXT) AS descriptor, \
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
                "installation is absent, uninstalled, or outside the requested scope".into(),
            )
        })?;
    Ok(LoadedActivationCandidate {
        slug: candidate
            .try_get("", "slug")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        registry: candidate
            .try_get("", "registry")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        repository: candidate
            .try_get("", "repository")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        data_owner_id: required_uuid_from_row(&candidate, "data_owner_id", backend)?,
        settings_instance_id: required_uuid_from_row(&candidate, "settings_instance_id", backend)?,
        namespace_instance_id: optional_uuid_from_row(
            &candidate,
            "namespace_instance_id",
            backend,
        )?,
        secret_instance_id: optional_uuid_from_row(&candidate, "secret_instance_id", backend)?,
        descriptor: decode_installed_descriptor(
            &candidate,
            "candidate installation descriptor does not match its persisted identity",
        )?,
        status: candidate
            .try_get("", "status")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        revision: candidate
            .try_get("", "revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
    })
}

async fn deprecate_active_predecessor(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    predecessor_installation_id: Uuid,
    candidate: &LoadedActivationCandidate,
) -> Result<PredecessorContinuity, ModuleInstallationError> {
    let predecessor = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT admission.revision, installation.slug, installation.version, \
                 installation.payload_digest, admission.payload_digest AS admission_payload_digest, \
                 installation.registry, installation.repository, installation.manifest_digest, \
                 installation.data_owner_id, installation.settings_instance_id, \
                 installation.namespace_instance_id, installation.secret_instance_id, \
                 CAST(installation.descriptor AS TEXT) AS descriptor \
                 FROM module_artifact_admissions admission \
                 JOIN module_artifact_installations installation \
                   ON installation.installation_id = admission.installation_id \
                 WHERE admission.installation_id = {} AND admission.status = 'active'",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(predecessor_installation_id)],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "serving predecessor became unavailable during activation".into(),
            )
        })?;
    let predecessor_revision: i64 = predecessor
        .try_get("", "revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let predecessor_descriptor = decode_installed_descriptor(
        &predecessor,
        "serving predecessor descriptor does not match its persisted identity",
    )?;
    let predecessor_registry: String = predecessor
        .try_get("", "registry")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let predecessor_repository: String = predecessor
        .try_get("", "repository")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let predecessor_manifest_digest: String = predecessor
        .try_get("", "manifest_digest")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if predecessor_registry != candidate.registry || predecessor_repository != candidate.repository
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "activation requires the predecessor repository for retained data-owner continuity"
                .into(),
        ));
    }
    if predecessor_descriptor.settings_schema_digest != candidate.descriptor.settings_schema_digest
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "activation requires equal artifact settings schemas until a guarded settings migration is available".into(),
        ));
    }
    let data_owner_id = required_uuid_from_row(&predecessor, "data_owner_id", backend)?;
    let settings_instance_id =
        required_uuid_from_row(&predecessor, "settings_instance_id", backend)?;
    let namespace_instance_id = if predecessor_descriptor.persistence_contract
        == candidate.descriptor.persistence_contract
    {
        optional_uuid_from_row(&predecessor, "namespace_instance_id", backend)?
    } else {
        candidate.namespace_instance_id
    };
    let secret_instance_id = if candidate.secret_instance_id.is_some() {
        optional_uuid_from_row(&predecessor, "secret_instance_id", backend)?
            .or(candidate.secret_instance_id)
    } else {
        None
    };
    let deactivated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_admissions \
                 SET status = 'inactive', revision = revision + 1 \
                 WHERE installation_id = {} AND revision = {} AND status = 'active'",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![
                backend.uuid_value(predecessor_installation_id),
                predecessor_revision.into(),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if deactivated.rows_affected() != 1 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "serving predecessor became stale during activation".into(),
        ));
    }
    let next_revision = predecessor_revision.checked_add(1).ok_or_else(|| {
        ModuleInstallationError::AdmissionRevisionConflict(
            "activation predecessor revision exceeds database range".into(),
        )
    })?;
    Ok(PredecessorContinuity {
        revision: next_revision,
        data_owner_id,
        settings_instance_id,
        namespace_instance_id,
        secret_instance_id,
        payload_digest: predecessor_descriptor.artifact_digest,
        manifest_digest: predecessor_manifest_digest,
    })
}

#[allow(clippy::too_many_arguments)]
async fn apply_governed_activation_fence(
    transaction: &DatabaseTransaction,
    scope: &ModuleInstallationScope,
    slug: &str,
    candidate_digest: &str,
    predecessor_digest: Option<&String>,
    predecessor_manifest_digest: Option<&String>,
    governed: Option<&GovernedArtifactActivation>,
    governed_security_registry: Option<&SecurityEpochRegistry>,
) -> Result<(), ModuleInstallationError> {
    let Some(governed) = governed else {
        return assert_no_unresolved_governed_checkpoint(transaction, scope, slug, "activation")
            .await;
    };
    if governed.operation_id.is_nil()
        || !crate::transition_coordinator::valid_observation_duration(governed.observation_duration)
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "governed activation requires a non-nil operation and a positive observation window no longer than seven days".into(),
        ));
    }
    assert_no_other_unresolved_governed_checkpoint(
        transaction,
        scope,
        slug,
        "governed activation",
        Some(governed.operation_id),
    )
    .await?;
    let (_, tenant_id) = scope_kind_and_optional_tenant(scope);
    let checkpoint = TransitionCheckpointStore::load_checkpoint(transaction, governed.operation_id)
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "governed activation checkpoint was not found".into(),
            )
        })?;
    if checkpoint.module_slug != slug
        || checkpoint.tenant_id != tenant_id
        || checkpoint.candidate_digest != candidate_digest
        || checkpoint.predecessor_digest.as_ref() != predecessor_digest
        || governed.expected_candidate_digest != candidate_digest
        || governed.expected_predecessor_digest.as_ref() != predecessor_digest
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "governed activation no longer matches the transition checkpoint's candidate or predecessor".into(),
        ));
    }
    if checkpoint.state != ModuleTransitionState::PreStaging {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
            "governed activation requires a pre-staging checkpoint, not `{}`",
            checkpoint.state.name()
        )));
    }
    let security_registry = governed_security_registry.ok_or_else(|| {
        ModuleInstallationError::Store("governed activation has no retained security epoch".into())
    })?;
    let mut coordinator = ModuleTransitionCoordinator::new(checkpoint);
    // Only holds written by this transition under the serving fence are
    // activation evidence. Do not scan unrelated retention records.
    let mut ledger = RetentionHoldLedger::new();
    if let (Some(payload_digest), Some(manifest_digest)) =
        (predecessor_digest, predecessor_manifest_digest)
    {
        let now = Utc::now();
        let observation =
            chrono::Duration::from_std(governed.observation_duration).map_err(|_| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "governed activation observation window is outside the supported range".into(),
                )
            })?;
        let expires_at = now
            .checked_add_signed(observation + chrono::Duration::hours(24))
            .ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "governed activation retention window is outside the supported range".into(),
                )
            })?;
        for target in [
            RetentionTarget::AdmittedPayloadCas {
                digest: payload_digest.clone(),
            },
            RetentionTarget::OciManifest {
                digest: manifest_digest.clone(),
            },
        ] {
            let hold = RetentionHoldRecord {
                hold_id: Uuid::new_v4(),
                target,
                kind: RetentionHoldKind::ActiveRolloutWindow {
                    operation_id: governed.operation_id,
                    expires_at,
                },
                created_at: now,
            };
            let persisted = RetentionHoldStore::insert_hold(transaction, &hold)
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            if persisted.hold_id != hold.hold_id
                || persisted.target != hold.target
                || persisted.kind != hold.kind
            {
                return Err(ModuleInstallationError::Store(
                    "stored predecessor retention hold differs from the activation".into(),
                ));
            }
            ledger
                .insert_record(persisted)
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        }
    } else if predecessor_digest.is_some() {
        return Err(ModuleInstallationError::Store(
            "serving predecessor manifest digest is missing for the governed retention hold".into(),
        ));
    }
    coordinator
        .advance_to_activating_with_ledger(
            security_registry,
            Some(&ledger),
            governed.observation_duration,
        )
        .map_err(|error| ModuleInstallationError::AdmissionRevisionConflict(error.to_string()))?;
    TransitionCheckpointStore::save_checkpoint(transaction, coordinator.checkpoint())
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn commit_activation_rows(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &ArtifactActivationRequest,
    candidate: &LoadedActivationCandidate,
    predecessor_installation_id: Option<Uuid>,
    predecessor_state: Option<&PredecessorContinuity>,
    permission_registration: ArtifactPermissionRegistrationStatus,
    operation_id: Uuid,
    installation_revision: i64,
) -> Result<(), ModuleInstallationError> {
    let (data_owner_id, settings_instance_id, namespace_instance_id, secret_instance_id) =
        predecessor_state
            .map(|state| {
                (
                    state.data_owner_id,
                    state.settings_instance_id,
                    state.namespace_instance_id,
                    state.secret_instance_id,
                )
            })
            .unwrap_or((
                candidate.data_owner_id,
                candidate.settings_instance_id,
                candidate.namespace_instance_id,
                candidate.secret_instance_id,
            ));
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_installations SET previous_installation_id = {}, \
                 data_owner_id = {}, settings_instance_id = {}, \
                 namespace_instance_id = {}, secret_instance_id = {} \
                 WHERE installation_id = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
            ),
            vec![
                backend.optional_uuid_value(predecessor_installation_id),
                backend.uuid_value(data_owner_id),
                backend.uuid_value(settings_instance_id),
                backend.optional_uuid_value(namespace_instance_id),
                backend.optional_uuid_value(secret_instance_id),
                backend.uuid_value(request.installation_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let activated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_admissions SET status = 'active', revision = revision + 1 \
                 WHERE installation_id = {} AND revision = {} \
                   AND status IN ('admitted', 'installed', 'inactive') \
                   AND permission_registration_status = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(request.installation_id),
                candidate.revision.into(),
                permission_registration.as_str().into(),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if activated.rows_affected() != 1 {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "installation became stale during activation".into(),
        ));
    }
    let values = match backend {
        SupportedBackend::Postgres => "$1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,NOW()",
        SupportedBackend::Sqlite => {
            "?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')"
        }
    };
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_activation_operations \
                 (operation_id, installation_id, predecessor_installation_id, expected_revision, \
                  installation_revision, predecessor_revision, actor_id, trace_id, correlation_id, reason, idempotency_key, committed_at) \
                 VALUES ({values})"
            ),
            vec![
                backend.uuid_value(operation_id),
                backend.uuid_value(request.installation_id),
                backend.optional_uuid_value(predecessor_installation_id),
                candidate.revision.into(),
                installation_revision.into(),
                predecessor_state.map(|state| state.revision).into(),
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
