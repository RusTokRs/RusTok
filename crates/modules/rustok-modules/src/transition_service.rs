//! Durable owner service for module transition convergence.

use rustok_api::{
    ModuleRetentionHoldView, ModuleTransitionCheckpointView, ModuleTransitionStateView,
};
use rustok_events::DomainEvent;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, Statement,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use std::time::Duration;

use chrono::Utc;
use rustok_api::manifest_hash::hash_manifest;

use crate::backend::SupportedBackend;
use crate::installation::GovernedArtifactActivation;
use crate::{
    ArtifactActivationRequest, ArtifactActivationResult, ControlPlaneInfrastructure,
    EvaluateReadinessCommand, ExecutorPoolIdentity, ExecutorReadinessError,
    ExecutorReadinessService, InstalledModuleArtifact, MAX_EXPIRED_RETENTION_HOLDS_PER_REAP,
    MigrationPreflightInput, MigrationPreflightReceipt, ModuleBindingIdempotency,
    ModuleCommandContext, ModuleInstallationScope, ModuleRuntimeBindingKind,
    ModuleTransitionCheckpoint, ModuleTransitionCoordinator, ModuleTransitionFinalizeCommand,
    ModuleTransitionState, ModuleTransitionWatchdogCursor, OwnerPlacementPolicy,
    ReleaseReadinessTarget, RetentionHoldReapCursor, RetentionHoldReapReport, RetentionHoldStore,
    SeaOrmArtifactInstallationStore, SeaOrmSecurityEpochStore, StartTransitionInput,
    TransitionCheckpointStore, TransitionCoordinatorError, TransitionStoreError, UpdateMode,
    data::uuid_from_row, evaluate_migration_preflight,
};

const OPERATION_KIND: &str = "finalize";

impl From<ModuleTransitionCheckpoint> for ModuleTransitionCheckpointView {
    fn from(checkpoint: ModuleTransitionCheckpoint) -> Self {
        let (state, state_details) = match checkpoint.state {
            crate::ModuleTransitionState::Preflighting => {
                (ModuleTransitionStateView::Preflighting, None)
            }
            crate::ModuleTransitionState::Fenced => (ModuleTransitionStateView::Fenced, None),
            crate::ModuleTransitionState::PreStaging => {
                (ModuleTransitionStateView::Prestaging, None)
            }
            crate::ModuleTransitionState::Activating => {
                (ModuleTransitionStateView::Activating, None)
            }
            crate::ModuleTransitionState::Observing { timeout_at } => (
                ModuleTransitionStateView::Observing,
                Some(format!("Timeout at {}", timeout_at.to_rfc3339())),
            ),
            crate::ModuleTransitionState::PointOfNoReturn {
                reason,
                committed_at,
            } => (
                ModuleTransitionStateView::PointOfNoReturn,
                Some(format!(
                    "Committed at {}: {}",
                    committed_at.to_rfc3339(),
                    reason
                )),
            ),
            crate::ModuleTransitionState::RecoveredToPredecessor { failure_reason, .. } => (
                ModuleTransitionStateView::RecoveredToPredecessor,
                Some(failure_reason),
            ),
            crate::ModuleTransitionState::Converged { finalized_at } => (
                ModuleTransitionStateView::Converged,
                Some(format!("Finalized at {}", finalized_at.to_rfc3339())),
            ),
            crate::ModuleTransitionState::InterventionRequired { failure_reason } => (
                ModuleTransitionStateView::InterventionRequired,
                Some(failure_reason),
            ),
        };

        Self {
            operation_id: checkpoint.operation_id.to_string(),
            // INVARIANT: persisted transition revisions are constrained to BIGINT
            revision: i64::try_from(checkpoint.revision)
                .expect("persisted transition revisions are constrained to BIGINT"),
            module_slug: checkpoint.module_slug,
            tenant_id: checkpoint.tenant_id.map(|tenant_id| tenant_id.to_string()),
            predecessor_digest: checkpoint.predecessor_digest,
            candidate_digest: checkpoint.candidate_digest,
            state,
            state_details,
            // INVARIANT: persisted transition security epochs are constrained to BIGINT
            security_epoch: i64::try_from(checkpoint.security_epoch.value())
                .expect("persisted transition security epochs are constrained to BIGINT"),
            // INVARIANT: persisted transition recovery attempts are constrained to INTEGER
            recovery_attempt_count: i32::try_from(checkpoint.recovery_attempt_count)
                .expect("persisted transition recovery attempts are constrained to INTEGER"),
            created_at: checkpoint.created_at.to_rfc3339(),
            updated_at: checkpoint.updated_at.to_rfc3339(),
        }
    }
}

impl From<crate::RetentionHoldRecord> for ModuleRetentionHoldView {
    fn from(record: crate::RetentionHoldRecord) -> Self {
        let (target_type, target_identity) = record.target.identity_key();
        Self {
            hold_id: record.hold_id.to_string(),
            target_type: target_type.to_string(),
            target_identity,
            // INVARIANT: RetentionHoldKind is a serializable enum
            kind: serde_json::to_string(&record.kind)
                .expect("retention hold kinds are serializable owner contracts"),
            created_at: record.created_at.to_rfc3339(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleTransitionFinalizeReceipt {
    pub checkpoint: ModuleTransitionCheckpoint,
    pub released_holds: u64,
    pub created: bool,
}

/// Command to start one governed *automatic* artifact transition.
///
/// The host supplies authenticated authorization, the exact admitted
/// candidate installation, its scope, and the executor topology facts
/// (placement policy and every pool that may serve or recover the
/// release). It does not supply a predecessor, migration classification,
/// readiness evidence, or checkpoint state: the owner resolves the
/// serving predecessor, derives data/settings preflight from the exact
/// admitted descriptors, executes smoke readiness through the injected
/// readiness service, and binds all of it to one durable checkpoint
/// before serving selection changes.
#[derive(Debug, Clone)]
pub struct GovernedArtifactTransitionCommand {
    pub candidate_installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_candidate_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
    /// Authenticated host fact. The owner rejects a command that did not
    /// pass the platform `modules:manage` authorization boundary.
    pub actor_can_manage_modules: bool,
    pub placement_policy: OwnerPlacementPolicy,
    pub required_pools: Vec<ExecutorPoolIdentity>,
    pub observation_duration: Duration,
}

/// Receipt of a governed automatic transition that reached `Observing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernedArtifactTransitionReceipt {
    pub checkpoint: ModuleTransitionCheckpoint,
    pub activation: ArtifactActivationResult,
    /// Owner-derived migration/data preflight evaluated by this call.
    /// `None` only when resuming a checkpoint that had already reached
    /// `Observing` in a previous call: the preflight was evaluated then,
    /// and the checkpoint plus activation operation are the durable
    /// evidence returned here.
    pub preflight: Option<MigrationPreflightReceipt>,
    /// Durable smoke-readiness receipts produced by this call for the
    /// local executor pool (candidate first, then predecessor). Empty
    /// only on the already-`Observing` resume path above.
    pub readiness_receipt_ids: Vec<Uuid>,
    pub resumed: bool,
}

#[derive(Debug, Error)]
pub enum GovernedArtifactTransitionError {
    #[error("governed transition command is invalid: {0}")]
    InvalidCommand(String),
    #[error("governed transition authorization denied")]
    AuthorizationDenied,
    #[error("governed transition conflict: {0}")]
    Conflict(String),
    #[error("governed transition preflight denied automatic mode: {reasons:?}")]
    PreflightFailed { reasons: Vec<String> },
    #[error(transparent)]
    Readiness(#[from] ExecutorReadinessError),
    #[error(transparent)]
    Coordinator(#[from] TransitionCoordinatorError),
    #[error("governed transition installation owner failed: {0}")]
    Installation(String),
    #[error("governed transition store failed: {0}")]
    Store(String),
}

#[derive(Debug, Error)]
pub enum ModuleTransitionServiceError {
    #[error("transition command is invalid: {0}")]
    InvalidCommand(String),
    #[error("module transition authorization denied")]
    AuthorizationDenied,
    #[error("transition checkpoint `{0}` was not found")]
    NotFound(Uuid),
    #[error("transition revision conflict: expected `{expected}`, current `{current}")]
    RevisionConflict { expected: u64, current: u64 },
    #[error("transition idempotency key was used for a different command")]
    IdempotencyConflict,
    #[error("transition operation is still in progress")]
    OperationInProgress,
    #[error(transparent)]
    Coordinator(#[from] TransitionCoordinatorError),
    #[error("transition store failed: {0}")]
    Store(String),
    #[error("transition outbox append failed: {0}")]
    Outbox(String),
}

/// Result of a loaded page. Individual row failures do not erase progress;
/// an error loading the page instead leaves the caller's position unchanged.
/// If admission stops partway through, next_cursor retains the input cursor
/// and scanned counts only the rows considered before that stop.
#[derive(Debug)]
pub struct ModuleTransitionWatchdogPage {
    pub scanned: usize,
    pub updated: Vec<ModuleTransitionCheckpoint>,
    pub next_cursor: Option<ModuleTransitionWatchdogCursor>,
    pub first_failure: Option<ModuleTransitionServiceError>,
}

fn map_finalize_operator_error(
    error: crate::ModuleInstallationError,
) -> ModuleTransitionServiceError {
    match error {
        crate::ModuleInstallationError::OperatorAuthorizationDenied => {
            ModuleTransitionServiceError::AuthorizationDenied
        }
        _ => ModuleTransitionServiceError::Store(error.to_string()),
    }
}

fn map_serving_gate_error(
    error: crate::ModuleInstallationError,
) -> GovernedArtifactTransitionError {
    match error {
        crate::ModuleInstallationError::OperatorAuthorizationDenied => {
            GovernedArtifactTransitionError::AuthorizationDenied
        }
        crate::ModuleInstallationError::ServingPolicyDenied => {
            GovernedArtifactTransitionError::Conflict(
                "current deployment serving approval is missing or stale".into(),
            )
        }
        crate::ModuleInstallationError::AdmissionRevisionConflict(_)
        | crate::ModuleInstallationError::DependencyLock(_)
        | crate::ModuleInstallationError::DependencyResolution(_) => {
            GovernedArtifactTransitionError::Conflict(
                "current installation or dependency selection is no longer eligible".into(),
            )
        }
        _ => GovernedArtifactTransitionError::Installation(error.to_string()),
    }
}

#[derive(Clone)]
pub struct SeaOrmModuleTransitionService {
    db: DatabaseConnection,
    infrastructure: ControlPlaneInfrastructure,
    serving_authorization: Option<crate::ArtifactServingAuthorization>,
}

impl SeaOrmModuleTransitionService {
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            infrastructure,
            serving_authorization: None,
        }
    }

    pub(crate) fn with_serving_authorization(
        mut self,
        authorization: crate::ArtifactServingAuthorization,
    ) -> Self {
        self.serving_authorization = Some(authorization);
        self
    }

    pub async fn checkpoint(
        &self,
        operation_id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<ModuleTransitionCheckpoint>, ModuleTransitionServiceError> {
        let checkpoint = TransitionCheckpointStore::load_checkpoint(&self.db, operation_id)
            .await
            .map_err(store_error)?;
        Ok(checkpoint.filter(|checkpoint| checkpoint.tenant_id == tenant_id))
    }

    /// Lists unresolved checkpoints in one scope, including checkpoints
    /// whose automatic progression stopped at `InterventionRequired`.
    pub async fn active_checkpoints(
        &self,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<ModuleTransitionCheckpoint>, ModuleTransitionServiceError> {
        TransitionCheckpointStore::list_active_checkpoints_for_tenant(&self.db, tenant_id)
            .await
            .map_err(store_error)
    }

    pub async fn active_checkpoint_for_module(
        &self,
        module_slug: &str,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<ModuleTransitionCheckpoint>, ModuleTransitionServiceError> {
        Ok(self
            .active_checkpoints(tenant_id)
            .await?
            .into_iter()
            .find(|checkpoint| checkpoint.module_slug == module_slug))
    }

    pub async fn active_observing_checkpoint_for_module(
        &self,
        module_slug: &str,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<ModuleTransitionCheckpoint>, ModuleTransitionServiceError> {
        Ok(self
            .active_checkpoints(tenant_id)
            .await?
            .into_iter()
            .find(|checkpoint| {
                checkpoint.module_slug == module_slug
                    && matches!(
                        checkpoint.state,
                        crate::ModuleTransitionState::Observing { .. }
                    )
            }))
    }

    pub async fn retention_holds(
        &self,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<crate::RetentionHoldRecord>, ModuleTransitionServiceError> {
        // A hold's global CAS digest does not establish tenant authority.
        // Derive the operation IDs from this scope in the same read snapshot.
        let transaction = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(database_error)?;
        let operation_ids =
            TransitionCheckpointStore::list_active_checkpoints_for_tenant(&transaction, tenant_id)
                .await
                .map_err(store_error)?
                .into_iter()
                .map(|checkpoint| checkpoint.operation_id)
                .collect::<Vec<_>>();
        let holds = RetentionHoldStore::list_active_rollout_holds_for_operations(
            &transaction,
            &operation_ids,
        )
        .await
        .map_err(store_error)?;
        transaction.commit().await.map_err(database_error)?;
        Ok(holds)
    }

    /// Recover the exact authenticated governed activation receipt before
    /// composing mutable executor readiness or loading deployment policy.
    pub async fn replay_authorized_governed_activation(
        &self,
        request: &ArtifactActivationRequest,
    ) -> Result<Option<GovernedArtifactTransitionReceipt>, GovernedArtifactTransitionError> {
        let authorization = self
            .serving_authorization
            .clone()
            .ok_or(GovernedArtifactTransitionError::AuthorizationDenied)?;
        let installations = SeaOrmArtifactInstallationStore::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
        .with_serving_authorization(authorization);
        let Some(activation) = installations
            .authorized_activation_replay(request)
            .await
            .map_err(map_serving_gate_error)?
        else {
            return Ok(None);
        };
        let tenant = match &request.scope {
            ModuleInstallationScope::Platform => None,
            ModuleInstallationScope::Tenant { tenant_id } => Some(*tenant_id),
        };
        let checkpoint = self
            .checkpoint(activation.operation_id, tenant)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?
            .ok_or_else(|| {
                GovernedArtifactTransitionError::Conflict(
                    "activation receipt does not belong to a governed checkpoint".into(),
                )
            })?;
        Ok(Some(GovernedArtifactTransitionReceipt {
            checkpoint,
            activation,
            preflight: None,
            readiness_receipt_ids: Vec::new(),
            resumed: true,
        }))
    }

    /// Starts one governed automatic artifact transition and drives it
    /// to `Observing`.
    ///
    /// Order is part of the safety contract: resolve the exact candidate
    /// and serving predecessor; derive migration/data preflight from
    /// their admitted descriptors (never from caller assertions); durably
    /// record the checkpoint in `PreStaging`; execute candidate and
    /// predecessor smoke readiness outside any database transaction and
    /// require automatic-mode eligibility on every required pool; only
    /// then change serving selection through the governed activation,
    /// which revalidates the checkpoint under the activation lock and
    /// commits checkpoint `Observing` plus predecessor retention in the
    /// same transaction as the selection change.
    ///
    /// A retry discovers the unresolved checkpoint for the same
    /// slug/scope/candidate and resumes it. A different unresolved
    /// governed transition for the slug, a changed predecessor, a
    /// maintenance-classified data/settings change, or missing smoke
    /// readiness on any required pool fails closed without changing
    /// serving selection. Maintenance-mode data/settings migrations are
    /// deliberately not started here: they require their dedicated
    /// guarded migration operations before any activation exists.
    pub async fn start_governed_automatic_artifact_transition(
        &self,
        command: GovernedArtifactTransitionCommand,
        readiness_services: &[ExecutorReadinessService],
    ) -> Result<GovernedArtifactTransitionReceipt, GovernedArtifactTransitionError> {
        validate_governed_command(&command)?;
        if readiness_services.is_empty() {
            return Err(GovernedArtifactTransitionError::InvalidCommand(
                "at least one executor readiness service must be composed".to_string(),
            ));
        }
        if !command.actor_can_manage_modules {
            return Err(GovernedArtifactTransitionError::AuthorizationDenied);
        }
        let tenant_id = match &command.scope {
            ModuleInstallationScope::Platform => None,
            ModuleInstallationScope::Tenant { tenant_id } => Some(*tenant_id),
        };
        let installations = SeaOrmArtifactInstallationStore::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        );
        let installations = match &self.serving_authorization {
            Some(authorization) => installations.with_serving_authorization(authorization.clone()),
            None => installations,
        };
        let activation_request = ArtifactActivationRequest {
            installation_id: command.candidate_installation_id,
            scope: command.scope.clone(),
            expected_revision: command.expected_candidate_revision,
            context: command.context.clone(),
            reason: command.reason.clone(),
        };
        if self.serving_authorization.is_some() {
            if let Some(receipt) = self
                .replay_authorized_governed_activation(&activation_request)
                .await?
            {
                return Ok(receipt);
            }
            installations
                .check_authorized_activation(&activation_request)
                .await
                .map_err(map_serving_gate_error)?;
        }
        let candidate = installations
            .load_admitted_installation_exact(command.candidate_installation_id, &command.scope)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Installation(error.to_string()))?;
        let candidate_digest = candidate.descriptor.artifact_digest.clone();

        let mut resumed = false;
        let mut checkpoint_to_resume = None;
        let existing_for_slug =
            TransitionCheckpointStore::list_active_checkpoints_for_tenant(&self.db, tenant_id)
                .await
                .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?
                .into_iter()
                .filter(|checkpoint| checkpoint.module_slug == candidate.release.slug)
                .collect::<Vec<_>>();
        if let Some(existing) = existing_for_slug
            .iter()
            .find(|checkpoint| checkpoint.candidate_digest == candidate_digest)
        {
            match &existing.state {
                ModuleTransitionState::Observing { .. } => {
                    if self.serving_authorization.is_some() {
                        return Err(GovernedArtifactTransitionError::Conflict(
                            "observing transition requires its exact activation receipt identity"
                                .into(),
                        ));
                    }
                    let activation = installations
                        .load_activation_result(existing.operation_id, &command.scope)
                        .await
                        .map_err(|error| {
                            GovernedArtifactTransitionError::Installation(error.to_string())
                        })?
                        .ok_or_else(|| {
                            GovernedArtifactTransitionError::Store(format!(
                                "observing governed checkpoint `{}` has no activation operation",
                                existing.operation_id
                            ))
                        })?;
                    return Ok(GovernedArtifactTransitionReceipt {
                        checkpoint: existing.clone(),
                        activation,
                        preflight: None,
                        readiness_receipt_ids: Vec::new(),
                        resumed: true,
                    });
                }
                ModuleTransitionState::Fenced | ModuleTransitionState::PreStaging => {
                    resumed = true;
                    checkpoint_to_resume = Some(existing.clone());
                }
                state => {
                    return Err(GovernedArtifactTransitionError::Conflict(format!(
                        "governed transition `{}` for this candidate is in `{}` and cannot be started again",
                        existing.operation_id,
                        state.name()
                    )));
                }
            }
        } else if let Some(other) = existing_for_slug.first() {
            return Err(GovernedArtifactTransitionError::Conflict(format!(
                "unresolved governed transition `{}` already owns module `{}` in this scope",
                other.operation_id, candidate.release.slug
            )));
        }

        let predecessor = installations
            .load_active_installation_for_scope(&command.scope, &candidate.release.slug)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Installation(error.to_string()))?;
        if predecessor
            .as_ref()
            .is_some_and(|artifact| artifact.installation_id == candidate.installation_id)
        {
            return Err(GovernedArtifactTransitionError::Conflict(
                "candidate installation is already the serving selection".to_string(),
            ));
        }
        let predecessor_digest = predecessor
            .as_ref()
            .map(|artifact| artifact.descriptor.artifact_digest.clone());
        if let Some(checkpoint) = &checkpoint_to_resume
            && checkpoint.predecessor_digest != predecessor_digest
        {
            return Err(GovernedArtifactTransitionError::Conflict(format!(
                "governed transition `{}` was staged against a different serving predecessor",
                checkpoint.operation_id
            )));
        }

        let operation_id = checkpoint_to_resume
            .as_ref()
            .map(|checkpoint| checkpoint.operation_id)
            .unwrap_or_else(|| self.infrastructure.new_id());
        let preflight = derive_governed_preflight(operation_id, &candidate, predecessor.as_ref())?;
        if !preflight.is_automatic_eligible() {
            return Err(GovernedArtifactTransitionError::PreflightFailed {
                reasons: preflight.denial_reasons.clone(),
            });
        }

        let serving_pools =
            select_governed_readiness_pools(readiness_services, &command, &candidate)?;
        let required_pools = serving_pools
            .iter()
            .map(|(pool, _)| pool.clone())
            .collect::<Vec<_>>();
        let security_registry = SeaOrmSecurityEpochStore::load_registry(&self.db)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        let _coordinator = match checkpoint_to_resume {
            Some(checkpoint) => {
                let mut coordinator = ModuleTransitionCoordinator::new(checkpoint);
                if coordinator.state() == &ModuleTransitionState::Fenced {
                    coordinator.advance_to_prestaging(&security_registry)?;
                    self.save_governed_checkpoint(
                        coordinator.checkpoint(),
                        predecessor
                            .as_ref()
                            .map(|artifact| artifact.installation_id),
                        Some(&command.context),
                    )
                    .await?;
                }
                coordinator
            }
            None => {
                let mut coordinator = ModuleTransitionCoordinator::start_transition(
                    StartTransitionInput {
                        operation_id,
                        module_slug: candidate.release.slug.clone(),
                        tenant_id,
                        predecessor_digest: predecessor_digest.clone(),
                        candidate_digest: candidate_digest.clone(),
                        affected_nodes: required_pools
                            .iter()
                            .map(|pool| pool.pool_id.clone())
                            .collect(),
                        preflight_receipt: preflight.clone(),
                        requested_mode: UpdateMode::Automatic,
                    },
                    &security_registry,
                )?;
                coordinator.advance_to_prestaging(&security_registry)?;
                self.save_governed_checkpoint(
                    coordinator.checkpoint(),
                    predecessor
                        .as_ref()
                        .map(|artifact| artifact.installation_id),
                    Some(&command.context),
                )
                .await?;
                coordinator
            }
        };

        let mut readiness_receipt_ids = Vec::new();
        // Every pool that can serve this release must smoke the candidate
        // and retained predecessor, not only the first matching service.
        for (pool, service) in &serving_pools {
            for artifact in std::iter::once(&candidate).chain(predecessor.iter()) {
                let receipt = service
                    .evaluate_readiness(readiness_command(&command, operation_id, artifact))
                    .await?;
                if receipt.pool_id != pool.pool_id
                    || receipt.pool_generation != pool.pool_generation
                    || receipt.runtime_fingerprint != pool.fingerprint.compute_digest()
                {
                    return Err(GovernedArtifactTransitionError::Conflict(
                        "executor readiness pool identity changed".into(),
                    ));
                }
                readiness_receipt_ids.push(receipt.id);
            }
        }
        // Every service writes the same owner's receipt ledger.
        let (_, first_service) = serving_pools.first().ok_or_else(|| {
            GovernedArtifactTransitionError::InvalidCommand("no eligible serving pool".into())
        })?;
        first_service
            .check_automatic_mode_eligibility(
                operation_id,
                &candidate,
                predecessor.as_ref(),
                &required_pools,
                &command.placement_policy,
            )
            .await?;

        let activation = match installations
            .activate_artifact_governed(
                activation_request,
                GovernedArtifactActivation {
                    operation_id,
                    expected_candidate_digest: candidate_digest,
                    expected_predecessor_digest: predecessor_digest,
                    observation_duration: command.observation_duration,
                },
            )
            .await
        {
            Ok(activation) => activation,
            Err(error) => {
                self.mark_governed_checkpoint_intervention_if_stale(
                    operation_id,
                    tenant_id,
                    &installations,
                    &command.scope,
                    &candidate.release.slug,
                    matches!(error, crate::ModuleInstallationError::ServingPolicyDenied),
                )
                .await
                .map_err(|mark_error| {
                    GovernedArtifactTransitionError::Store(format!(
                        "governed activation failed ({error}); recording intervention also failed ({mark_error})"
                    ))
                })?;
                return Err(map_serving_gate_error(error));
            }
        };
        let checkpoint = self
            .checkpoint(operation_id, tenant_id)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?
            .ok_or_else(|| {
                GovernedArtifactTransitionError::Store(format!(
                    "governed checkpoint `{operation_id}` is missing after activation"
                ))
            })?;
        Ok(GovernedArtifactTransitionReceipt {
            checkpoint,
            activation,
            preflight: Some(preflight),
            readiness_receipt_ids,
            resumed,
        })
    }

    /// Marks a still-`PreStaging` governed checkpoint
    /// `InterventionRequired` when activation proved its staged
    /// predecessor pair or security epoch stale. Transient activation
    /// failures leave the checkpoint resumable; a stale pair can never
    /// become valid again for this operation, so automatic action stops
    /// and the checkpoint surfaces to operators instead of fencing the
    /// module forever in an ambiguous state.
    async fn mark_governed_checkpoint_intervention_if_stale(
        &self,
        operation_id: Uuid,
        tenant_id: Option<Uuid>,
        installations: &SeaOrmArtifactInstallationStore,
        scope: &ModuleInstallationScope,
        module_slug: &str,
        policy_denied: bool,
    ) -> Result<(), GovernedArtifactTransitionError> {
        let Some(observed) = self
            .checkpoint(operation_id, tenant_id)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?
        else {
            return Ok(());
        };
        if !matches!(
            observed.state,
            ModuleTransitionState::Fenced | ModuleTransitionState::PreStaging
        ) {
            return Ok(());
        }
        let mut reasons = Vec::new();
        if policy_denied {
            reasons.push(
                "deployment serving approval changed after the transition was staged".to_string(),
            );
        }
        let security_registry = SeaOrmSecurityEpochStore::load_registry(&self.db)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        if security_registry
            .validate_epoch(observed.security_epoch)
            .is_err()
        {
            reasons.push("security epoch advanced after the transition was staged".to_string());
        }
        let current_predecessor = installations
            .load_active_installation_for_scope(scope, module_slug)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Installation(error.to_string()))?;
        let current_predecessor_digest = current_predecessor
            .as_ref()
            .map(|artifact| artifact.descriptor.artifact_digest.clone());
        if observed.predecessor_digest != current_predecessor_digest {
            reasons.push("serving predecessor changed after the transition was staged".to_string());
        }
        if reasons.is_empty() {
            return Ok(());
        }
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        match tenant_id {
            Some(tenant_id) => crate::backend::set_tenant_scope(&transaction, tenant_id).await,
            None => crate::backend::set_platform_scope(&transaction).await,
        }
        .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        let current = TransitionCheckpointStore::load_checkpoint(&transaction, operation_id)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        let Some(current) = current else {
            return Ok(());
        };
        if current.revision != observed.revision
            || !matches!(
                current.state,
                ModuleTransitionState::Fenced | ModuleTransitionState::PreStaging
            )
        {
            return Ok(());
        }
        let mut coordinator = ModuleTransitionCoordinator::new(current);
        coordinator.require_intervention(format!(
            "Governed transition cannot activate: {}",
            reasons.join("; ")
        ))?;
        TransitionCheckpointStore::save_checkpoint(&transaction, coordinator.checkpoint())
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        transaction
            .commit()
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))
    }

    async fn save_governed_checkpoint(
        &self,
        checkpoint: &ModuleTransitionCheckpoint,
        expected_predecessor: Option<Uuid>,
        context: Option<&ModuleCommandContext>,
    ) -> Result<(), GovernedArtifactTransitionError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        match checkpoint.tenant_id {
            Some(tenant_id) => crate::backend::set_tenant_scope(&transaction, tenant_id).await,
            None => crate::backend::set_platform_scope(&transaction).await,
        }
        .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        let scope = match checkpoint.tenant_id {
            Some(tenant_id) => ModuleInstallationScope::Tenant { tenant_id },
            None => ModuleInstallationScope::Platform,
        };
        let operator = self
            .serving_authorization
            .as_ref()
            .map(|authority| &authority.operator);
        if let Some(operator) = operator {
            operator
                .authorize_identity(
                    &transaction,
                    &scope,
                    context.ok_or(GovernedArtifactTransitionError::AuthorizationDenied)?,
                )
                .await
                .map_err(map_serving_gate_error)?;
        }
        if operator.is_some() {
            crate::SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(
                &transaction,
            )
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        }
        // Serialize governed checkpoint creation with static settings commits.
        // The platform row is shared by tenant and platform checkpoints for
        // this slug and is held until this transaction commits or rolls back.
        crate::installation::acquire_artifact_activation_lock(
            &transaction,
            &ModuleInstallationScope::Platform,
            &checkpoint.module_slug,
        )
        .await
        .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;

        if let Some(operator) = operator {
            operator
                .authorize_operator(
                    &transaction,
                    &scope,
                    context.ok_or(GovernedArtifactTransitionError::AuthorizationDenied)?,
                )
                .await
                .map_err(map_serving_gate_error)?;
        }

        // Retain the epoch through staging, not only its unlocked preflight.
        let security_registry = SeaOrmSecurityEpochStore::load_registry_for_commit(&transaction)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        security_registry
            .validate_epoch(checkpoint.security_epoch)
            .map_err(|error| GovernedArtifactTransitionError::Conflict(error.to_string()))?;

        // The earlier discovery and preflight happened outside this
        // transaction. Recheck after acquiring the common lock, otherwise
        // concurrent starts can both stage and a serving mutation can leave
        // the checkpoint pinned to a predecessor that is no longer active.
        if crate::lifecycle_transition_fence::has_journal_claim(
            &transaction,
            &scope,
            &checkpoint.module_slug,
        )
        .await
        .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?
        {
            return Err(GovernedArtifactTransitionError::Conflict(format!(
                "module `{}` has an active lifecycle journal claim in an overlapping scope",
                checkpoint.module_slug,
            )));
        }
        let conflicts = match checkpoint.tenant_id {
            Some(tenant_id) => {
                TransitionCheckpointStore::list_active_checkpoints_for_slug_and_tenant_or_platform(
                    &transaction,
                    &checkpoint.module_slug,
                    tenant_id,
                )
                .await
            }
            None => {
                TransitionCheckpointStore::list_active_checkpoints_for_slug(
                    &transaction,
                    &checkpoint.module_slug,
                )
                .await
            }
        }
        .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        if let Some(other) = conflicts
            .iter()
            .find(|other| other.operation_id != checkpoint.operation_id)
        {
            return Err(GovernedArtifactTransitionError::Conflict(format!(
                "unresolved governed transition `{}` already owns module `{}` in an overlapping scope",
                other.operation_id, checkpoint.module_slug,
            )));
        }
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        let current_predecessor = crate::installation::active_predecessor_installation(
            &transaction,
            &scope,
            &checkpoint.module_slug,
            backend,
        )
        .await
        .map_err(|error| GovernedArtifactTransitionError::Installation(error.to_string()))?;
        if current_predecessor != expected_predecessor {
            return Err(GovernedArtifactTransitionError::Conflict(
                "serving predecessor changed while the transition was being staged".to_string(),
            ));
        }
        TransitionCheckpointStore::save_checkpoint(&transaction, checkpoint)
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
        if let Some(operator) = operator {
            operator
                .ensure_authority_at_commit(
                    &transaction,
                    &scope,
                    context.ok_or(GovernedArtifactTransitionError::AuthorizationDenied)?,
                )
                .await
                .map_err(map_serving_gate_error)?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))
    }

    pub async fn finalize(
        &self,
        command: ModuleTransitionFinalizeCommand,
    ) -> Result<ModuleTransitionFinalizeReceipt, ModuleTransitionServiceError> {
        validate_command(&command)?;
        if !command.actor_can_manage_modules {
            return Err(ModuleTransitionServiceError::AuthorizationDenied);
        }
        let request_digest = request_digest(&command)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(database_error)?;
        match command.context.tenant_id {
            Some(tenant_id) => crate::backend::set_tenant_scope(&transaction, tenant_id).await,
            None => crate::backend::set_platform_scope(&transaction).await,
        }
        .map_err(database_error)?;
        let scope = match command.context.tenant_id {
            Some(tenant_id) => ModuleInstallationScope::Tenant { tenant_id },
            None => ModuleInstallationScope::Platform,
        };
        let operator = self
            .serving_authorization
            .as_ref()
            .map(|authority| &authority.operator);
        if let Some(operator) = operator {
            operator
                .authorize_identity(&transaction, &scope, &command.context)
                .await
                .map_err(map_finalize_operator_error)?;
        }
        if let Some(receipt) = load_operation(&transaction, &command, &request_digest).await? {
            if let Some(operator) = operator {
                operator
                    .authorize_operator(&transaction, &scope, &command.context)
                    .await
                    .map_err(map_finalize_operator_error)?;
                operator
                    .ensure_authority_at_commit(&transaction, &scope, &command.context)
                    .await
                    .map_err(map_finalize_operator_error)?;
            }
            transaction.commit().await.map_err(database_error)?;
            return Ok(receipt);
        }
        // Discover the slug without locking the checkpoint or its receipt.
        let located =
            TransitionCheckpointStore::load_checkpoint(&transaction, command.operation_id)
                .await
                .map_err(store_error)?
                .ok_or(ModuleTransitionServiceError::NotFound(command.operation_id))?;
        if located.tenant_id != command.context.tenant_id {
            return Err(ModuleTransitionServiceError::AuthorizationDenied);
        }
        if operator.is_some() {
            crate::SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(
                &transaction,
            )
            .await
            .map_err(database_error)?;
        }
        crate::installation::acquire_artifact_activation_lock(
            &transaction,
            &ModuleInstallationScope::Platform,
            &located.module_slug,
        )
        .await
        .map_err(database_error)?;
        if let Some(operator) = operator {
            operator
                .authorize_operator(&transaction, &scope, &command.context)
                .await
                .map_err(map_finalize_operator_error)?;
        }
        // A concurrent exact retry may have committed while we waited.
        if let Some(receipt) = load_operation(&transaction, &command, &request_digest).await? {
            if let Some(operator) = operator {
                operator
                    .ensure_authority_at_commit(&transaction, &scope, &command.context)
                    .await
                    .map_err(map_finalize_operator_error)?;
            }
            transaction.commit().await.map_err(database_error)?;
            return Ok(receipt);
        }
        let checkpoint =
            TransitionCheckpointStore::load_checkpoint(&transaction, command.operation_id)
                .await
                .map_err(store_error)?
                .ok_or(ModuleTransitionServiceError::NotFound(command.operation_id))?;
        if checkpoint.tenant_id != command.context.tenant_id
            || checkpoint.module_slug != located.module_slug
        {
            return Err(ModuleTransitionServiceError::AuthorizationDenied);
        }
        if checkpoint.revision != command.expected_revision {
            return Err(ModuleTransitionServiceError::RevisionConflict {
                expected: command.expected_revision,
                current: checkpoint.revision,
            });
        }
        // Slug -> epoch -> receipt/FK -> checkpoint/outbox. No later
        // slug acquisition or shared-to-exclusive epoch upgrade is allowed.
        let security_registry = SeaOrmSecurityEpochStore::load_registry_for_commit(&transaction)
            .await
            .map_err(database_error)?;
        if let Some(receipt) = reserve_operation(&transaction, &command, &request_digest).await? {
            if let Some(operator) = operator {
                operator
                    .ensure_authority_at_commit(&transaction, &scope, &command.context)
                    .await
                    .map_err(map_finalize_operator_error)?;
            }
            transaction.commit().await.map_err(database_error)?;
            return Ok(receipt);
        }
        let mut coordinator = ModuleTransitionCoordinator::new(checkpoint);
        // Judge freshness at owner admission, after the slug, epoch and
        // receipt waits. An exact completed replay already returned above.
        coordinator.finalize_convergence_at(&security_registry, self.infrastructure.now())?;
        TransitionCheckpointStore::save_checkpoint(&transaction, coordinator.checkpoint())
            .await
            .map_err(store_error)?;
        let released_holds =
            RetentionHoldStore::release_holds_for_operation(&transaction, command.operation_id)
                .await
                .map_err(store_error)?;
        let receipt = ModuleTransitionFinalizeReceipt {
            checkpoint: coordinator.checkpoint().clone(),
            released_holds,
            created: true,
        };
        complete_operation(&transaction, command.context.idempotency_key, &receipt).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleTransitionFinalized {
                        operation_id: command.operation_id,
                        module_slug: receipt.checkpoint.module_slug.clone(),
                        revision: receipt.checkpoint.revision,
                        released_holds,
                    },
                ),
            )
            .await
            .map_err(|error| ModuleTransitionServiceError::Outbox(error.to_string()))?;
        if let Some(operator) = operator {
            operator
                .ensure_authority_at_commit(&transaction, &scope, &command.context)
                .await
                .map_err(map_finalize_operator_error)?;
        }
        transaction.commit().await.map_err(database_error)?;
        Ok(receipt)
    }

    /// Sweeps active transition checkpoints against the durable security
    /// epoch and their observation windows.
    ///
    /// Convergence is an attested decision, never an automatic timeout
    /// consequence: the checkpoint model records no positive health evidence
    /// during `Observing`, so an elapsed window proves nothing about the
    /// candidate. The watchdog therefore marks both stale-epoch and
    /// expired-window checkpoints `InterventionRequired`. That state stops
    /// automatic transition action but deliberately does not change serving
    /// selection; an operator must explicitly rollback or deactivate the
    /// candidate through the installation owner if traffic must move. The
    /// only convergence path is the explicit, actor-authorized
    /// [`finalize`](Self::finalize) command before intervention is required.
    /// After the point of no return, preserve the forward-only checkpoint:
    /// generic intervention would incorrectly permit predecessor recovery.
    /// A failed checkpoint transaction does not stop processing other
    /// checkpoints in the loaded page. The result keeps both their progress
    /// and the first failure. A missing next cursor on a completed page
    /// ends the cycle. The host may stop admission before the next
    /// checkpoint; a transaction already started is not cancelled here.
    pub async fn evaluate_watchdog(
        &self,
        after: Option<ModuleTransitionWatchdogCursor>,
        mut may_admit: impl FnMut() -> bool,
    ) -> Result<ModuleTransitionWatchdogPage, ModuleTransitionServiceError> {
        let mut page = ModuleTransitionWatchdogPage {
            scanned: 0,
            updated: Vec::new(),
            next_cursor: after,
            first_failure: None,
        };
        if !may_admit() {
            return Ok(page);
        }
        let candidates = TransitionCheckpointStore::watchdog_candidates(&self.db, after)
            .await
            .map_err(store_error)?;
        if !may_admit() {
            return Ok(page);
        }
        // Read the monotonic epoch after the candidate page. Governed
        // checkpoints are committed under an epoch fence, so a newer page
        // must never be compared with an older epoch snapshot. Advances
        // after this read can be handled on a later pass: finalization
        // still checks the current epoch in its own transaction.
        let security_registry = SeaOrmSecurityEpochStore::load_registry(&self.db)
            .await
            .map_err(database_error)?;
        for candidate in candidates.rows {
            if !may_admit() {
                return Ok(page);
            }
            page.scanned += 1;
            let observed = match candidate {
                Ok(checkpoint) => checkpoint,
                Err(error) => {
                    if page.first_failure.is_none() {
                        page.first_failure = Some(store_error(error));
                    }
                    continue;
                }
            };
            if observed.state.is_terminal()
                || matches!(
                    &observed.state,
                    ModuleTransitionState::PointOfNoReturn { .. }
                )
            {
                continue;
            }
            let stale_epoch = security_registry
                .validate_epoch(observed.security_epoch)
                .is_err();
            let timed_out = observed
                .state
                .observation_window_elapsed(self.infrastructure.now());
            let failure_reason = if stale_epoch {
                format!(
                    "Security epoch preemption: epoch {} is stale; current epoch is {}. Automatic rollback requires a fresh owner policy grant and was not attempted; serving selection was not changed by the watchdog.",
                    observed.security_epoch.value(),
                    security_registry.current_epoch().value(),
                )
            } else if timed_out {
                "Observation window elapsed without an explicit finalize attestation; \
                 no positive health evidence is recorded for the candidate, so automatic \
                 convergence is not permitted. Operator intervention is required; serving \
                 selection was not changed by the watchdog."
                    .to_string()
            } else {
                continue;
            };

            match self
                .require_watchdog_intervention(&observed, failure_reason)
                .await
            {
                Ok(Some(checkpoint)) => page.updated.push(checkpoint),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(
                        operation_id = %observed.operation_id,
                        error_code = "module_transition_watchdog_checkpoint_failed",
                        "Watchdog could not reconcile one checkpoint"
                    );
                    if page.first_failure.is_none() {
                        page.first_failure = Some(error);
                    }
                }
            }
        }
        page.next_cursor = candidates.next_cursor;
        Ok(page)
    }

    async fn require_watchdog_intervention(
        &self,
        observed: &ModuleTransitionCheckpoint,
        failure_reason: String,
    ) -> Result<Option<ModuleTransitionCheckpoint>, ModuleTransitionServiceError> {
        let transaction = self.db.begin().await.map_err(database_error)?;
        match observed.tenant_id {
            Some(tenant_id) => crate::backend::set_tenant_scope(&transaction, tenant_id).await,
            None => crate::backend::set_platform_scope(&transaction).await,
        }
        .map_err(database_error)?;
        let current =
            TransitionCheckpointStore::load_checkpoint(&transaction, observed.operation_id)
                .await
                .map_err(store_error)?
                .ok_or(ModuleTransitionServiceError::NotFound(
                    observed.operation_id,
                ))?;
        if current.revision != observed.revision || current.state.is_terminal() {
            return Ok(None);
        }
        let mut coordinator = ModuleTransitionCoordinator::new(current);
        coordinator.require_intervention(failure_reason.clone())?;
        if let Err(error) =
            TransitionCheckpointStore::save_checkpoint(&transaction, coordinator.checkpoint()).await
        {
            // A competing finalize, rollback, or worker can win after our
            // reload. Never publish evidence for a checkpoint we did not advance.
            if matches!(
                &error,
                TransitionStoreError::RevisionConflict { expected, current, .. } if current > expected
            ) {
                transaction.rollback().await.map_err(database_error)?;
                return Ok(None);
            }
            return Err(store_error(error));
        }
        // The event name is historical: automatic action stopped, but
        // serving selection did not change.
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope(
                    coordinator.checkpoint().tenant_id,
                    None,
                    DomainEvent::ModuleTransitionFailedClosed {
                        operation_id: coordinator.checkpoint().operation_id,
                        module_slug: coordinator.checkpoint().module_slug.clone(),
                        revision: coordinator.checkpoint().revision,
                        failure_reason,
                    },
                ),
            )
            .await
            .map_err(|error| ModuleTransitionServiceError::Outbox(error.to_string()))?;
        transaction.commit().await.map_err(database_error)?;
        Ok(Some(coordinator.checkpoint().clone()))
    }
}

pub async fn evaluate_transition_watchdog(
    db: &DatabaseConnection,
    after: Option<ModuleTransitionWatchdogCursor>,
    may_admit: impl FnMut() -> bool,
) -> Result<ModuleTransitionWatchdogPage, ModuleTransitionServiceError> {
    SeaOrmModuleTransitionService::with_infrastructure(
        db.clone(),
        ControlPlaneInfrastructure::for_database(db.clone()),
    )
    .evaluate_watchdog(after, may_admit)
    .await
}

/// Deletes one bounded batch of elapsed rollout-window retention holds.
/// Hosts run this independently of checkpoint evaluation so retention stays
/// time-bounded even when a transition is never finalized or rolled back.
pub async fn reap_expired_retention_holds(
    db: &DatabaseConnection,
    after: Option<RetentionHoldReapCursor>,
) -> Result<(RetentionHoldReapReport, Option<RetentionHoldReapCursor>), ModuleTransitionServiceError>
{
    RetentionHoldStore::reap_expired_holds(
        db,
        Utc::now(),
        MAX_EXPIRED_RETENTION_HOLDS_PER_REAP,
        after,
    )
    .await
    .map_err(store_error)
}

fn validate_governed_command(
    command: &GovernedArtifactTransitionCommand,
) -> Result<(), GovernedArtifactTransitionError> {
    let invalid =
        |message: &str| GovernedArtifactTransitionError::InvalidCommand(message.to_string());
    if command.candidate_installation_id.is_nil()
        || command.expected_candidate_revision == 0
        || command.expected_candidate_revision > i64::MAX as u64
        || command.reason.trim().is_empty()
    {
        return Err(invalid(
            "candidate identity, positive expected revision, and a non-empty reason are required",
        ));
    }
    if matches!(
        command.scope,
        ModuleInstallationScope::Tenant { tenant_id } if tenant_id.is_nil()
    ) || !command.scope.matches_command_context(&command.context)
    {
        return Err(invalid(
            "command context does not match the candidate installation scope",
        ));
    }
    command
        .context
        .validate()
        .map_err(|error| invalid(&error.to_string()))?;
    if !crate::transition_coordinator::valid_observation_duration(command.observation_duration) {
        return Err(invalid(
            "observation duration must be positive and no longer than seven days",
        ));
    }
    if command.required_pools.is_empty() {
        return Err(invalid(
            "at least one required executor pool must be configured",
        ));
    }
    for (index, pool) in command.required_pools.iter().enumerate() {
        pool.validate()?;
        for other in &command.required_pools[..index] {
            if other.pool_id == pool.pool_id && other.pool_generation == pool.pool_generation {
                return Err(invalid(
                    "required executor pools must not repeat a pool generation",
                ));
            }
        }
    }
    Ok(())
}

fn readiness_command(
    command: &GovernedArtifactTransitionCommand,
    operation_id: Uuid,
    artifact: &InstalledModuleArtifact,
) -> EvaluateReadinessCommand {
    EvaluateReadinessCommand {
        operation_id,
        target: ReleaseReadinessTarget {
            release_digest: artifact.reference.digest.clone(),
            descriptor: artifact.descriptor.clone(),
            payload_digest: artifact.descriptor.artifact_digest.clone(),
            installed_artifact: artifact.clone(),
        },
        policy: command.placement_policy.clone(),
        context: command.context.clone(),
        actor_can_manage_modules: command.actor_can_manage_modules,
    }
}

/// Prove the composed identities match the complete host-declared topology.
/// Filter only pools whose registered runtime does not support the payload;
/// placement policy and actual smoke failures of relevant pools deny selection.
fn select_governed_readiness_pools<'a>(
    services: &'a [ExecutorReadinessService],
    command: &GovernedArtifactTransitionCommand,
    candidate: &InstalledModuleArtifact,
) -> Result<
    Vec<(ExecutorPoolIdentity, &'a ExecutorReadinessService)>,
    GovernedArtifactTransitionError,
> {
    if services.len() != command.required_pools.len() {
        return Err(GovernedArtifactTransitionError::InvalidCommand(
            "composed readiness services must match every declared pool".into(),
        ));
    }
    let mut selected = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for service in services {
        let pool = service.pool_identity()?;
        if !command.required_pools.contains(&pool)
            || !seen.insert((pool.pool_id.clone(), pool.pool_generation))
        {
            return Err(GovernedArtifactTransitionError::InvalidCommand(
                "composed readiness service identity is missing, duplicate or stale".into(),
            ));
        }
        if service.supports_payload_kind(candidate.descriptor.payload_kind) {
            command.placement_policy.enforce(&pool)?;
            selected.push((pool, service));
        }
    }
    if selected.is_empty() {
        return Err(GovernedArtifactTransitionError::InvalidCommand(
            "no declared pool supports the candidate payload kind".into(),
        ));
    }
    Ok(selected)
}

/// Canonical digest standing for "no brokered data schema" in preflight
/// receipts (SHA-256 of the empty byte string).
const EMPTY_DATA_SCHEMA_DIGEST: &str =
    "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn artifact_data_schema_digest(descriptor: &crate::ModuleArtifactDescriptor) -> String {
    if let Some(contract) = &descriptor.persistence_contract {
        contract.schema_digest.clone()
    } else if let Some(digest) = &descriptor.data_schema_digest {
        digest.clone()
    } else {
        EMPTY_DATA_SCHEMA_DIGEST.to_string()
    }
}

/// Derives migration/data preflight from the exact admitted descriptors.
///
/// Dynamic artifacts carry no SQL or DDL: brokered-data safety is a
/// property of the declared persistence contract and data schema. An
/// identical contract means the candidate serves the predecessor's
/// namespace unchanged; any contract or data-schema change would switch
/// namespaces or require a cross-revision copy and is therefore
/// maintenance-only. A settings-schema change is likewise not
/// automatically migratable (no guarded settings migration exists), and
/// lifecycle bindings that are not declared idempotency-`Required`
/// cannot prove their enable/disable effects are compensable, so they
/// deny automatic mode as potentially irreversible.
fn derive_governed_preflight(
    operation_id: Uuid,
    candidate: &InstalledModuleArtifact,
    predecessor: Option<&InstalledModuleArtifact>,
) -> Result<MigrationPreflightReceipt, GovernedArtifactTransitionError> {
    let settings_changed = predecessor.is_some_and(|artifact| {
        artifact.descriptor.settings_schema_digest != candidate.descriptor.settings_schema_digest
    });
    let requires_cross_revision_data_copy = predecessor.is_some_and(|artifact| {
        artifact.descriptor.persistence_contract != candidate.descriptor.persistence_contract
            || artifact.descriptor.data_schema_digest != candidate.descriptor.data_schema_digest
    });
    let mut migration_reasons = Vec::new();
    let runtime_changed = predecessor.is_some_and(|artifact| {
        artifact.descriptor.payload_kind != candidate.descriptor.payload_kind
            || artifact.descriptor.runtime_abi != candidate.descriptor.runtime_abi
    });
    if runtime_changed {
        migration_reasons.push(
            "Artifact runtime kind or ABI changed; automatic recovery pools are not equivalent"
                .into(),
        );
    }
    if settings_changed {
        migration_reasons.push(
            "Artifact settings schema changed and no guarded settings migration is available"
                .to_string(),
        );
    }
    if requires_cross_revision_data_copy {
        migration_reasons.push(
            "Artifact persistence contract or data schema changed across revisions".to_string(),
        );
    }
    let has_irreversible_external_effects = candidate.descriptor.bindings.iter().any(|binding| {
        matches!(
            binding.kind,
            ModuleRuntimeBindingKind::PreEnable
                | ModuleRuntimeBindingKind::PostEnable
                | ModuleRuntimeBindingKind::PreDisable
                | ModuleRuntimeBindingKind::PostDisable
                | ModuleRuntimeBindingKind::DataUpgrade
        ) && binding.idempotency != ModuleBindingIdempotency::Required
    });
    let plan = serde_json::json!({
        "contract": "rustok.governed_artifact_migration_plan.v1",
        "module_slug": candidate.release.slug,
        "source": predecessor.map(|artifact| serde_json::json!({
            "installation_id": artifact.installation_id,
            "payload_digest": artifact.descriptor.artifact_digest,
            "manifest_digest": artifact.reference.digest,
            "persistence_contract": artifact.descriptor.persistence_contract,
            "data_schema_digest": artifact.descriptor.data_schema_digest,
            "settings_schema_digest": artifact.descriptor.settings_schema_digest,
        })),
        "target": {
            "installation_id": candidate.installation_id,
            "payload_digest": candidate.descriptor.artifact_digest,
            "manifest_digest": candidate.reference.digest,
            "persistence_contract": candidate.descriptor.persistence_contract,
            "data_schema_digest": candidate.descriptor.data_schema_digest,
            "settings_schema_digest": candidate.descriptor.settings_schema_digest,
        },
    });
    let migration_plan_digest = hash_manifest(&plan)
        .map(|digest| format!("sha256:{digest}"))
        .map_err(|error| GovernedArtifactTransitionError::Store(error.to_string()))?;
    let target_schema_digest = artifact_data_schema_digest(&candidate.descriptor);
    let source_schema_digest = predecessor
        .map(|artifact| artifact_data_schema_digest(&artifact.descriptor))
        .unwrap_or_else(|| target_schema_digest.clone());
    Ok(evaluate_migration_preflight(MigrationPreflightInput {
        operation_id,
        module_slug: candidate.release.slug.clone(),
        source_schema_digest,
        target_schema_digest,
        migration_plan_digest,
        migration_safety: if runtime_changed
            || settings_changed
            || requires_cross_revision_data_copy
        {
            rustok_core::MigrationSafetyAssessment::MaintenanceRequired {
                reasons: migration_reasons,
                locks_table: false,
                is_destructive: false,
            }
        } else {
            rustok_core::MigrationSafetyAssessment::AdditiveSafe
        },
        settings_guard_installed: !settings_changed,
        has_irreversible_external_effects,
        requires_cross_revision_data_copy,
    }))
}

fn validate_command(
    command: &ModuleTransitionFinalizeCommand,
) -> Result<(), ModuleTransitionServiceError> {
    if command.operation_id.is_nil() || command.expected_revision == 0 {
        return Err(ModuleTransitionServiceError::InvalidCommand(
            "operation identity and expected revision must be positive".to_string(),
        ));
    }
    command
        .context
        .validate()
        .map_err(|error| ModuleTransitionServiceError::InvalidCommand(error.to_string()))
}

fn request_digest(
    command: &ModuleTransitionFinalizeCommand,
) -> Result<String, ModuleTransitionServiceError> {
    crate::idempotency::semantic_request_digest(command)
        .map_err(|error| ModuleTransitionServiceError::Store(error.to_string()))
}

async fn reserve_operation(
    transaction: &DatabaseTransaction,
    command: &ModuleTransitionFinalizeCommand,
    request_digest: &str,
) -> Result<Option<ModuleTransitionFinalizeReceipt>, ModuleTransitionServiceError> {
    let backend =
        SupportedBackend::new(transaction.get_database_backend()).map_err(database_error)?;
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_transition_operations \
                 (idempotency_key, operation_kind, request_digest, actor_id, tenant_id, trace_id, \
                  correlation_id, operation_id, created_at) \
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}) \
                 ON CONFLICT (idempotency_key) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.now_sql(),
            ),
            vec![
                sea_orm::Value::Uuid(Some(command.context.idempotency_key)),
                OPERATION_KIND.into(),
                request_digest.to_owned().into(),
                sea_orm::Value::Uuid(Some(command.context.actor_id)),
                command
                    .context
                    .tenant_id
                    .map(|tenant_id| sea_orm::Value::Uuid(Some(tenant_id)))
                    .unwrap_or(sea_orm::Value::Uuid(None)),
                command.context.trace_id.clone().into(),
                sea_orm::Value::Uuid(Some(command.context.correlation_id)),
                sea_orm::Value::Uuid(Some(command.operation_id)),
            ],
        ))
        .await
        .map_err(database_error)?;
    if inserted.rows_affected() == 1 {
        return Ok(None);
    }
    load_operation(transaction, command, request_digest).await
}

async fn load_operation<C: ConnectionTrait>(
    connection: &C,
    command: &ModuleTransitionFinalizeCommand,
    request_digest: &str,
) -> Result<Option<ModuleTransitionFinalizeReceipt>, ModuleTransitionServiceError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(database_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation_kind, request_digest, actor_id, tenant_id, trace_id, \
                 correlation_id, operation_id, receipt_json \
                 FROM module_transition_operations WHERE idempotency_key = {}",
                backend.placeholder(1),
            ),
            vec![sea_orm::Value::Uuid(Some(command.context.idempotency_key))],
        ))
        .await
        .map_err(database_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    validate_operation_row(&row, backend, command, request_digest)?;
    let receipt_json: Option<String> = row.try_get("", "receipt_json").map_err(database_error)?;
    let Some(receipt_json) = receipt_json else {
        return Err(ModuleTransitionServiceError::OperationInProgress);
    };
    let mut receipt: ModuleTransitionFinalizeReceipt = serde_json::from_str(&receipt_json)
        .map_err(|error| ModuleTransitionServiceError::Store(error.to_string()))?;
    receipt.created = false;
    Ok(Some(receipt))
}

fn validate_operation_row(
    row: &QueryResult,
    backend: SupportedBackend,
    command: &ModuleTransitionFinalizeCommand,
    request_digest: &str,
) -> Result<(), ModuleTransitionServiceError> {
    let stored_tenant = backend
        .optional_uuid_from_row(row, "tenant_id")
        .map_err(database_error)?;
    let matches = row
        .try_get::<String>("", "operation_kind")
        .map_err(database_error)?
        == OPERATION_KIND
        && row
            .try_get::<String>("", "request_digest")
            .map_err(database_error)?
            == request_digest
        && uuid_from_row(row, "actor_id", backend).map_err(database_error)?
            == command.context.actor_id
        && stored_tenant == command.context.tenant_id
        && uuid_from_row(row, "operation_id", backend).map_err(database_error)?
            == command.operation_id;
    if matches {
        Ok(())
    } else {
        Err(ModuleTransitionServiceError::IdempotencyConflict)
    }
}

async fn complete_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    receipt: &ModuleTransitionFinalizeReceipt,
) -> Result<(), ModuleTransitionServiceError> {
    let backend =
        SupportedBackend::new(transaction.get_database_backend()).map_err(database_error)?;
    let receipt_json = serde_json::to_string(receipt)
        .map_err(|error| ModuleTransitionServiceError::Store(error.to_string()))?;
    let result = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_transition_operations SET resulting_revision = {}, \
                 receipt_json = {}, completed_at = {} \
                 WHERE idempotency_key = {} AND completed_at IS NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.now_sql(),
                backend.placeholder(3),
            ),
            vec![
                i64::try_from(receipt.checkpoint.revision)
                    .map_err(|_| {
                        ModuleTransitionServiceError::Store(
                            "transition revision exceeds database range".to_string(),
                        )
                    })?
                    .into(),
                receipt_json.into(),
                sea_orm::Value::Uuid(Some(idempotency_key)),
            ],
        ))
        .await
        .map_err(database_error)?;
    if result.rows_affected() != 1 {
        return Err(ModuleTransitionServiceError::OperationInProgress);
    }
    Ok(())
}

fn store_error(error: TransitionStoreError) -> ModuleTransitionServiceError {
    match error {
        TransitionStoreError::CheckpointNotFound(operation_id) => {
            ModuleTransitionServiceError::NotFound(operation_id)
        }
        TransitionStoreError::RevisionConflict {
            expected, current, ..
        } => ModuleTransitionServiceError::RevisionConflict { expected, current },
        error => ModuleTransitionServiceError::Store(error.to_string()),
    }
}

fn database_error(error: impl std::fmt::Display) -> ModuleTransitionServiceError {
    ModuleTransitionServiceError::Store(error.to_string())
}

#[cfg(test)]
mod preflight_tests {
    use super::*;
    use crate::{
        ArtifactReleaseRef, ModuleArtifactDescriptor, ModuleDependencyLockGraph,
        OciArtifactReference,
    };

    fn installed(version: &str, marker: char) -> InstalledModuleArtifact {
        let digest = format!("sha256:{}", marker.to_string().repeat(64));
        let descriptor: ModuleArtifactDescriptor = serde_json::from_value(serde_json::json!({
            "schema_version": crate::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            "slug": "sample_module", "version": version, "payload_kind": "rhai",
            "module_kind": "optional", "runtime_abi": "rustok:module/runtime@1",
            "platform_compatibility": "^0.1", "artifact_digest": digest,
            "entrypoint": "main"
        }))
        .unwrap();
        descriptor.validate().unwrap();
        InstalledModuleArtifact {
            installation_id: Uuid::new_v4(),
            data_owner_id: Uuid::new_v4(),
            namespace_instance_id: None,
            secret_instance_id: None,
            settings_instance_id: Uuid::new_v4(),
            scope: ModuleInstallationScope::Platform,
            reference: OciArtifactReference {
                registry: "registry.example".to_owned(),
                repository: "modules/sample_module".to_owned(),
                digest: digest.clone(),
            },
            release: ArtifactReleaseRef {
                slug: descriptor.slug.clone(),
                version: version.to_owned(),
                digest,
            },
            payload_media_type: descriptor.payload_kind.oci_layer_media_type().to_owned(),
            descriptor,
            dependency_lock: ModuleDependencyLockGraph::create(1, vec![]).unwrap(),
            capability_grant_revision: 1,
            installed_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn staging_rechecks_overlapping_checkpoints_and_predecessor_under_lock() {
        use sea_orm::{ConnectOptions, ConnectionTrait, Database};
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        crate::migrations::m20260902_000046_module_transition_and_retention_tables::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        for sql in [
            "CREATE TABLE module_security_epoch (singleton_id INTEGER PRIMARY KEY, epoch INTEGER NOT NULL, last_reason TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "INSERT INTO module_security_epoch VALUES (1, 1, 'initial', '1970-01-01T00:00:00+00:00')",
            "CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY(scope_kind, scope_tenant_key, slug))",
            "CREATE TABLE module_static_tenant_lifecycle (tenant_id BLOB NOT NULL, module_slug TEXT NOT NULL, active_idempotency_key BLOB, active_claimed_at TEXT, claim_owner TEXT NOT NULL DEFAULT 'journal')",
            "CREATE TABLE module_artifact_installations (installation_id TEXT PRIMARY KEY, scope_kind TEXT, tenant_id TEXT, slug TEXT)",
            "CREATE TABLE module_artifact_admissions (installation_id TEXT PRIMARY KEY, status TEXT)",
            "CREATE TABLE module_artifact_uninstall_operations (installation_id TEXT)",
        ] {
            db.execute_unprepared(sql).await.unwrap();
        }
        let service = SeaOrmModuleTransitionService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default(),
        );
        let tenant_a = Uuid::new_v4();
        let tenant_b = Uuid::new_v4();
        let now = Utc::now();
        let make = |tenant_id| ModuleTransitionCheckpoint {
            operation_id: Uuid::new_v4(),
            revision: 1,
            module_slug: "sample_module".into(),
            tenant_id,
            predecessor_digest: None,
            candidate_digest: "candidate".into(),
            state: ModuleTransitionState::PreStaging,
            security_epoch: crate::GlobalSecurityEpoch::INITIAL,
            fences: crate::ConflictFenceSet::new(vec![]),
            recovery_attempt_count: 0,
            created_at: now,
            updated_at: now,
        };
        let first = make(Some(tenant_a));
        service
            .save_governed_checkpoint(&first, None, None)
            .await
            .unwrap();
        let duplicate = make(Some(tenant_a));
        assert!(matches!(
            service
                .save_governed_checkpoint(&duplicate, None, None)
                .await,
            Err(GovernedArtifactTransitionError::Conflict(_))
        ));
        let other_tenant = make(Some(tenant_b));
        service
            .save_governed_checkpoint(&other_tenant, None, None)
            .await
            .unwrap();
        let platform = make(None);
        assert!(matches!(
            service
                .save_governed_checkpoint(&platform, None, None)
                .await,
            Err(GovernedArtifactTransitionError::Conflict(_))
        ));
        assert!(
            TransitionCheckpointStore::load_checkpoint(&db, platform.operation_id)
                .await
                .unwrap()
                .is_none()
        );

        let mut other_slug = make(None);
        other_slug.module_slug = "other".into();
        assert!(matches!(
            service
                .save_governed_checkpoint(&other_slug, Some(Uuid::new_v4()), None)
                .await,
            Err(GovernedArtifactTransitionError::Conflict(_))
        ));
        assert!(
            TransitionCheckpointStore::load_checkpoint(&db, other_slug.operation_id)
                .await
                .unwrap()
                .is_none()
        );
        let predecessor = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO module_artifact_installations VALUES (?1, 'platform', NULL, 'other')",
            vec![predecessor.to_string().into()],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO module_artifact_admissions VALUES (?1, 'active')",
            vec![predecessor.to_string().into()],
        ))
        .await
        .unwrap();
        other_slug.predecessor_digest = Some("predecessor".into());
        assert!(matches!(
            service
                .save_governed_checkpoint(&other_slug, None, None)
                .await,
            Err(GovernedArtifactTransitionError::Conflict(_))
        ));
        service
            .save_governed_checkpoint(&other_slug, Some(predecessor), None)
            .await
            .unwrap();

        let mut platform_first = make(None);
        platform_first.module_slug = "third".into();
        service
            .save_governed_checkpoint(&platform_first, None, None)
            .await
            .unwrap();
        let mut tenant_after = make(Some(tenant_b));
        tenant_after.module_slug = "third".into();
        assert!(matches!(
            service
                .save_governed_checkpoint(&tenant_after, None, None)
                .await,
            Err(GovernedArtifactTransitionError::Conflict(_))
        ));

        // A journal claim is durable evidence even after its lease has expired.
        // A platform transition overlaps it, while a different tenant does not.
        db.execute_raw(Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO module_static_tenant_lifecycle \
             (tenant_id, module_slug, active_idempotency_key, active_claimed_at, claim_owner) \
             VALUES (?1, 'claimed', ?2, '2000-01-01T00:00:00Z', 'journal')",
            vec![tenant_a.into(), Uuid::new_v4().into()],
        ))
        .await
        .unwrap();
        let mut same_tenant = make(Some(tenant_a));
        same_tenant.module_slug = "claimed".into();
        assert!(matches!(
            service
                .save_governed_checkpoint(&same_tenant, None, None)
                .await,
            Err(GovernedArtifactTransitionError::Conflict(_))
        ));
        assert!(
            TransitionCheckpointStore::load_checkpoint(&db, same_tenant.operation_id)
                .await
                .unwrap()
                .is_none()
        );
        let mut platform_claimed = make(None);
        platform_claimed.module_slug = "claimed".into();
        assert!(matches!(
            service
                .save_governed_checkpoint(&platform_claimed, None, None)
                .await,
            Err(GovernedArtifactTransitionError::Conflict(_))
        ));
        let mut different_tenant = make(Some(tenant_b));
        different_tenant.module_slug = "claimed".into();
        service
            .save_governed_checkpoint(&different_tenant, None, None)
            .await
            .unwrap();
        db.execute_unprepared("UPDATE module_static_tenant_lifecycle SET active_idempotency_key = NULL WHERE module_slug = 'claimed'")
            .await.unwrap();
        service
            .save_governed_checkpoint(&same_tenant, None, None)
            .await
            .unwrap();
    }

    #[test]
    fn unchanged_admitted_contract_preserves_automatic_eligibility_and_exact_identity() {
        let predecessor = installed("1.0.0", 'a');
        let candidate = installed("2.0.0", 'b');
        let operation_id = Uuid::new_v4();
        let receipt =
            derive_governed_preflight(operation_id, &candidate, Some(&predecessor)).unwrap();
        assert!(receipt.is_automatic_eligible());
        assert_eq!(receipt.operation_id, operation_id);
        assert_eq!(receipt.module_slug, candidate.release.slug);
        assert_eq!(receipt.source_schema_digest, EMPTY_DATA_SCHEMA_DIGEST);
        assert_eq!(receipt.target_schema_digest, EMPTY_DATA_SCHEMA_DIGEST);
        assert_eq!(
            receipt.migration_plan_digest,
            derive_governed_preflight(operation_id, &candidate, Some(&predecessor))
                .unwrap()
                .migration_plan_digest
        );
        assert!(
            derive_governed_preflight(operation_id, &candidate, None)
                .unwrap()
                .is_automatic_eligible()
        );
    }

    #[test]
    fn admitted_settings_data_and_lifecycle_changes_cannot_bypass_preflight() {
        let predecessor = installed("1.0.0", 'a');
        let candidate = installed("2.0.0", 'b');
        let changed_digest = format!("sha256:{}", "c".repeat(64));
        let mut settings = candidate.clone();
        settings.descriptor.settings_schema_digest = Some(changed_digest.clone());
        let mut data = candidate.clone();
        data.descriptor.data_schema_digest = Some(changed_digest.clone());
        let mut persistence = candidate.clone();
        persistence.descriptor.persistence_contract = Some(crate::ArtifactPersistenceContract {
            revision: 1,
            schema_digest: changed_digest.clone(),
            indexes: vec![],
        });
        let mut runtime = candidate.clone();
        runtime.descriptor.payload_kind = crate::ArtifactPayloadKind::WasmComponent;
        let mut lifecycle = candidate;
        lifecycle.descriptor.bindings.push(
            serde_json::from_value(serde_json::json!({
                "id": "enable", "kind": "post_enable", "entrypoint": "on_enable",
                "input_schema_digest": changed_digest, "output_schema_digest": changed_digest,
                "permission": "sample_module.manage", "idempotency": "best_effort",
                "limit_profile": "default"
            }))
            .unwrap(),
        );
        for candidate in [settings, data, persistence, runtime, lifecycle] {
            let receipt =
                derive_governed_preflight(Uuid::new_v4(), &candidate, Some(&predecessor)).unwrap();
            assert_eq!(receipt.mode, UpdateMode::Maintenance);
            assert!(!receipt.is_automatic_eligible());
            assert!(!receipt.denial_reasons.is_empty());
        }
    }
}
