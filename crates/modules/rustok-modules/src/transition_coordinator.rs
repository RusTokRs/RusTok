//! Unified durable transition coordinator and single-attempt recovery orchestrator.
//!
//! Orchestrates the complete module release lifecycle:
//! Preflighting -> Fenced -> PreStaging -> Activating -> Observing -> Converged
//! or RecoveredToPredecessor.
//!
//! Enforces the platform invariant: exactly one automatic recovery attempt is
//! permitted per transition, preventing infinite flapping or release oscillation.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;
use uuid::Uuid;

use crate::{
    ConflictFenceSet, GlobalSecurityEpoch, MigrationPreflightReceipt, ModuleCommandContext,
    RetentionHoldLedger, RetentionTarget, SecurityEpochConflictError, SecurityEpochRegistry,
    UpdateMode,
};

// One observation-window bound for service admission, activation and the
// coordinator itself. It also leaves room for the additional retention grace.
pub(crate) fn valid_observation_duration(duration: Duration) -> bool {
    !duration.is_zero() && duration <= Duration::from_secs(7 * 24 * 60 * 60)
}

/// Lifecycle states of a durable module transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "details")]
pub enum ModuleTransitionState {
    /// Initial phase: validating DDL safety, settings compatibility, and epoch.
    Preflighting,
    /// Deterministic conflict-fence set derived and recorded on the
    /// checkpoint (recorded contract; see `conflict_fences` module docs).
    Fenced,
    /// Candidate payload is pre-staged on the node's non-serving standby slot.
    PreStaging,
    /// Traffic cutover in progress.
    Activating,
    /// Serving live traffic under active health observation.
    Observing { timeout_at: DateTime<Utc> },
    /// Point of no return committed: irreversible migration, compensating, or candidate-only settings active. Rollback window is closed.
    PointOfNoReturn {
        reason: String,
        committed_at: DateTime<Utc>,
    },
    /// Direct predecessor successfully promoted back to serving; incident contained.
    RecoveredToPredecessor {
        failure_reason: String,
        recovered_at: DateTime<Utc>,
    },
    /// Explicit, actor-authorized finalize attested the candidate and the
    /// transition converged. (An elapsed observation window alone never
    /// converges a transition: no health evidence is recorded while
    /// observing, so the watchdog stops automatic action and requires
    /// operator intervention instead.)
    Converged { finalized_at: DateTime<Utc> },
    /// Automatic transition action is exhausted or forbidden. This state
    /// deliberately does not claim that serving selection changed: the
    /// candidate may still be serving until an operator explicitly rolls it
    /// back or deactivates it through the installation owner.
    InterventionRequired { failure_reason: String },
}

impl ModuleTransitionState {
    /// Whether automatic transition progression has stopped.
    ///
    /// `InterventionRequired` is terminal for automatic actors, but it is
    /// not a resolved transition: the explicit operator recovery path may
    /// still move it to `RecoveredToPredecessor`. Use
    /// [`Self::is_unresolved`] when the question is whether operators still
    /// need to discover and close the checkpoint.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::RecoveredToPredecessor { .. }
                | Self::Converged { .. }
                | Self::InterventionRequired { .. }
        )
    }

    /// Whether the checkpoint is waiting for an explicit operator decision.
    pub fn requires_operator_attention(&self) -> bool {
        matches!(self, Self::InterventionRequired { .. })
    }

    /// Whether the transition has not reached a resolved outcome.
    ///
    /// Only convergence and completed predecessor recovery resolve a
    /// checkpoint. In particular, `InterventionRequired` remains unresolved
    /// even though automatic actors must not progress it further.
    pub fn is_unresolved(&self) -> bool {
        !matches!(
            self,
            Self::RecoveredToPredecessor { .. } | Self::Converged { .. }
        )
    }

    pub(crate) fn observation_window_elapsed(&self, now: DateTime<Utc>) -> bool {
        matches!(self, Self::Observing { timeout_at } if now >= *timeout_at)
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Preflighting => "preflighting",
            Self::Fenced => "fenced",
            Self::PreStaging => "prestaging",
            Self::Activating => "activating",
            Self::Observing { .. } => "observing",
            Self::PointOfNoReturn { .. } => "point_of_no_return",
            Self::RecoveredToPredecessor { .. } => "recovered_to_predecessor",
            Self::Converged { .. } => "converged",
            Self::InterventionRequired { .. } => "intervention_required",
        }
    }
}

/// Durable checkpoint capturing the complete immutable facts of a transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleTransitionCheckpoint {
    pub operation_id: Uuid,
    /// Monotonic owner revision used by every transition command for CAS.
    pub revision: u64,
    pub module_slug: String,
    pub tenant_id: Option<Uuid>,
    pub predecessor_digest: Option<String>,
    pub candidate_digest: String,
    pub state: ModuleTransitionState,
    pub security_epoch: GlobalSecurityEpoch,
    pub fences: ConflictFenceSet,
    pub recovery_attempt_count: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TransitionCoordinatorError {
    #[error("Transition observation window elapsed")]
    ObservationWindowElapsed,
    #[error("Observation duration must be positive and no longer than seven days")]
    InvalidObservationDuration,
    #[error("Checkpoint revision {0} cannot advance within the durable revision range")]
    CheckpointRevisionExhausted(u64),
    #[error("Invalid state transition from `{from}` to `{to}`")]
    InvalidStateTransition { from: String, to: String },
    #[error("Security epoch conflict: {0}")]
    SecurityEpochStale(#[from] SecurityEpochConflictError),
    #[error("Preflight validation failed: {0}")]
    PreflightFailed(String),
    #[error("Single-attempt recovery limit exhausted: {0}")]
    RecoveryLimitExhausted(String),
    #[error("Operation is already in terminal state `{0}`")]
    OperationAlreadyTerminal(String),
    #[error(
        "Predecessor retention hold missing for digest `{0}`: predecessor bytes must be protected from GC during transition"
    )]
    PredecessorRetentionMissing(String),
    #[error("Conflict fence validation failed: {0}")]
    ConflictFenceViolation(String),
    #[error("Past point of no return for operation `{0}`: {1}; rollback is forbidden")]
    PastPointOfNoReturn(Uuid, String),
}

/// Input for starting a governed module transition.
#[derive(Debug, Clone)]
pub struct StartTransitionInput {
    pub operation_id: Uuid,
    pub module_slug: String,
    pub tenant_id: Option<Uuid>,
    pub predecessor_digest: Option<String>,
    pub candidate_digest: String,
    pub affected_nodes: Vec<String>,
    pub preflight_receipt: MigrationPreflightReceipt,
    pub requested_mode: UpdateMode,
}

/// Authenticated command that closes the observation window of one exact
/// durable transition revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleTransitionFinalizeCommand {
    pub operation_id: Uuid,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    /// Authenticated host fact. The owner rejects a command that did not pass
    /// the platform `modules:manage` authorization boundary.
    pub actor_can_manage_modules: bool,
}

/// Durable transition coordinator managing lifecycle state, fences, and recovery limits.
#[derive(Debug, Clone)]
pub struct ModuleTransitionCoordinator {
    checkpoint: ModuleTransitionCheckpoint,
}

impl ModuleTransitionCoordinator {
    pub fn new(checkpoint: ModuleTransitionCheckpoint) -> Self {
        Self { checkpoint }
    }

    pub fn checkpoint(&self) -> &ModuleTransitionCheckpoint {
        &self.checkpoint
    }

    pub fn state(&self) -> &ModuleTransitionState {
        &self.checkpoint.state
    }

    /// Evaluates preflight, validates the security epoch, derives and
    /// records the deterministic conflict-fence set, and starts the
    /// transition.
    pub fn start_transition(
        input: StartTransitionInput,
        security_registry: &SecurityEpochRegistry,
    ) -> Result<Self, TransitionCoordinatorError> {
        if input.operation_id.is_nil()
            || input.module_slug.trim().is_empty()
            || input.preflight_receipt.operation_id != input.operation_id
            || input.preflight_receipt.module_slug != input.module_slug
        {
            return Err(TransitionCoordinatorError::PreflightFailed(
                "Preflight receipt does not match the transition operation and module".to_string(),
            ));
        }

        // 1. Verify the complete preflight, not only its mode projection.
        if input.requested_mode == UpdateMode::Automatic
            && !input.preflight_receipt.is_automatic_eligible()
        {
            let reasons = input.preflight_receipt.denial_reasons.join("; ");
            return Err(TransitionCoordinatorError::PreflightFailed(format!(
                "Automatic update mode denied by preflight: {}",
                reasons
            )));
        }

        // 2. Validate current security epoch
        let current_epoch = security_registry.current_epoch();
        security_registry.validate_epoch(current_epoch)?;

        // 3. Derive deterministic conflict fence set
        let fences = ConflictFenceSet::derive_module_update_fences(
            &input.module_slug,
            input.tenant_id,
            &input.affected_nodes,
        );

        let now = Utc::now();
        let checkpoint = ModuleTransitionCheckpoint {
            operation_id: input.operation_id,
            revision: 1,
            module_slug: input.module_slug,
            tenant_id: input.tenant_id,
            predecessor_digest: input.predecessor_digest,
            candidate_digest: input.candidate_digest,
            state: ModuleTransitionState::Fenced,
            security_epoch: current_epoch,
            fences,
            recovery_attempt_count: 0,
            created_at: now,
            updated_at: now,
        };

        Ok(Self { checkpoint })
    }

    /// Revalidates that the transition is active, the security epoch has not drifted,
    /// and that any existing predecessor digest is actively protected by a retention hold.
    pub fn revalidate_mutation_preconditions(
        &self,
        security_registry: &SecurityEpochRegistry,
        retention_ledger: Option<&RetentionHoldLedger>,
    ) -> Result<(), TransitionCoordinatorError> {
        self.ensure_active()?;
        security_registry.validate_epoch(self.checkpoint.security_epoch)?;

        if let (Some(predecessor_digest), Some(ledger)) =
            (&self.checkpoint.predecessor_digest, retention_ledger)
        {
            let target_source = RetentionTarget::SourceCasBlob {
                digest: predecessor_digest.clone(),
            };
            let target_payload = RetentionTarget::AdmittedPayloadCas {
                digest: predecessor_digest.clone(),
            };
            if ledger.active_holds_count(&target_source) == 0
                && ledger.active_holds_count(&target_payload) == 0
            {
                return Err(TransitionCoordinatorError::PredecessorRetentionMissing(
                    predecessor_digest.clone(),
                ));
            }
        }

        Ok(())
    }

    /// Advances the transition to pre-staging candidate payload on standby node slots.
    pub fn advance_to_prestaging(
        &mut self,
        security_registry: &SecurityEpochRegistry,
    ) -> Result<(), TransitionCoordinatorError> {
        self.revalidate_mutation_preconditions(security_registry, None)?;

        if self.checkpoint.state != ModuleTransitionState::Fenced {
            return Err(TransitionCoordinatorError::InvalidStateTransition {
                from: self.checkpoint.state.name().to_string(),
                to: "prestaging".to_string(),
            });
        }

        self.advance_revision()?;
        self.checkpoint.state = ModuleTransitionState::PreStaging;
        self.checkpoint.updated_at = Utc::now();
        Ok(())
    }

    /// Advances the transition to activating candidate and entering observation window.
    pub fn advance_to_activating(
        &mut self,
        security_registry: &SecurityEpochRegistry,
        observation_duration: Duration,
    ) -> Result<(), TransitionCoordinatorError> {
        self.advance_to_activating_with_ledger(security_registry, None, observation_duration)
    }

    /// Advances the transition to activating candidate and entering observation window,
    /// strictly verifying predecessor retention hold when a retention ledger is provided.
    pub fn advance_to_activating_with_ledger(
        &mut self,
        security_registry: &SecurityEpochRegistry,
        retention_ledger: Option<&RetentionHoldLedger>,
        observation_duration: Duration,
    ) -> Result<(), TransitionCoordinatorError> {
        self.revalidate_mutation_preconditions(security_registry, retention_ledger)?;

        if self.checkpoint.state != ModuleTransitionState::PreStaging {
            return Err(TransitionCoordinatorError::InvalidStateTransition {
                from: self.checkpoint.state.name().to_string(),
                to: "activating".to_string(),
            });
        }

        if !valid_observation_duration(observation_duration) {
            return Err(TransitionCoordinatorError::InvalidObservationDuration);
        }
        let now = Utc::now();
        let duration = chrono::Duration::from_std(observation_duration)
            .map_err(|_| TransitionCoordinatorError::InvalidObservationDuration)?;
        let timeout_at = now
            .checked_add_signed(duration)
            .ok_or(TransitionCoordinatorError::InvalidObservationDuration)?;
        self.advance_revision()?;
        self.checkpoint.state = ModuleTransitionState::Observing { timeout_at };
        self.checkpoint.updated_at = now;
        Ok(())
    }

    /// Records a completed direct-predecessor recovery.
    ///
    /// The installation owner calls this only inside the transaction that
    /// already changed serving selection. `InterventionRequired` is terminal
    /// for automatic actors, but this explicit operator recovery is the
    /// intervention it requests; converged and already-recovered checkpoints
    /// remain immutable. If the recovery attempt limit is exhausted, the
    /// checkpoint stays in intervention-required state.
    pub fn record_predecessor_recovery(
        &mut self,
        reason: String,
    ) -> Result<(), TransitionCoordinatorError> {
        if matches!(
            self.checkpoint.state,
            ModuleTransitionState::RecoveredToPredecessor { .. }
                | ModuleTransitionState::Converged { .. }
        ) {
            return Err(TransitionCoordinatorError::OperationAlreadyTerminal(
                self.checkpoint.state.name().to_string(),
            ));
        }

        self.ensure_before_point_of_no_return()?;

        // Single-attempt recovery invariant enforcement
        if self.checkpoint.recovery_attempt_count >= 1 {
            let msg = format!(
                "Automatic recovery already attempted ({}); operator intervention is required to prevent oscillation: {}",
                self.checkpoint.recovery_attempt_count, reason
            );
            self.advance_revision()?;
            self.checkpoint.state = ModuleTransitionState::InterventionRequired {
                failure_reason: msg.clone(),
            };
            self.checkpoint.updated_at = Utc::now();
            return Err(TransitionCoordinatorError::RecoveryLimitExhausted(msg));
        }

        self.advance_revision()?;
        self.checkpoint.recovery_attempt_count += 1;
        self.checkpoint.state = ModuleTransitionState::RecoveredToPredecessor {
            failure_reason: reason,
            recovered_at: Utc::now(),
        };
        self.checkpoint.updated_at = Utc::now();
        Ok(())
    }

    /// Commits point-of-no-return and expands conflict fences to include full traffic, job, and write fences
    /// before any compensating, non-transactional, destructive, or irreversible effect.
    ///
    /// Once committed, rollback is permanently forbidden and recovery attempts fail closed.
    pub fn commit_point_of_no_return(
        &mut self,
        reason: String,
        security_registry: &SecurityEpochRegistry,
        affected_nodes: &[String],
    ) -> Result<(), TransitionCoordinatorError> {
        self.revalidate_mutation_preconditions(security_registry, None)?;

        if self.checkpoint.state.is_terminal() {
            return Err(TransitionCoordinatorError::OperationAlreadyTerminal(
                self.checkpoint.state.name().to_string(),
            ));
        }

        self.ensure_before_point_of_no_return()?;

        let fences = ConflictFenceSet::derive_point_of_no_return_fences(
            &self.checkpoint.module_slug,
            self.checkpoint.tenant_id,
            affected_nodes,
        );

        self.advance_revision()?;
        self.checkpoint.fences = fences;
        self.checkpoint.state = ModuleTransitionState::PointOfNoReturn {
            reason,
            committed_at: Utc::now(),
        };
        self.checkpoint.updated_at = Utc::now();
        Ok(())
    }

    /// Advances from PointOfNoReturn to Converged once the irreversible effect has completed.
    pub fn advance_point_of_no_return_to_converged(
        &mut self,
        security_registry: &SecurityEpochRegistry,
    ) -> Result<(), TransitionCoordinatorError> {
        self.revalidate_mutation_preconditions(security_registry, None)?;

        match self.checkpoint.state {
            ModuleTransitionState::PointOfNoReturn { .. } => {
                self.advance_revision()?;
                self.checkpoint.state = ModuleTransitionState::Converged {
                    finalized_at: Utc::now(),
                };
                self.checkpoint.updated_at = Utc::now();
                Ok(())
            }
            _ => Err(TransitionCoordinatorError::InvalidStateTransition {
                from: self.checkpoint.state.name().to_string(),
                to: "converged".to_string(),
            }),
        }
    }

    /// Finalizes an observed transition before its deadline or completes a
    /// forward-only transition past the point of no return.
    pub fn finalize_convergence(
        &mut self,
        security_registry: &SecurityEpochRegistry,
    ) -> Result<(), TransitionCoordinatorError> {
        self.finalize_convergence_at(security_registry, Utc::now())
    }

    pub(crate) fn finalize_convergence_at(
        &mut self,
        security_registry: &SecurityEpochRegistry,
        now: DateTime<Utc>,
    ) -> Result<(), TransitionCoordinatorError> {
        self.revalidate_mutation_preconditions(security_registry, None)?;
        if self.checkpoint.state.observation_window_elapsed(now) {
            return Err(TransitionCoordinatorError::ObservationWindowElapsed);
        }

        match self.checkpoint.state {
            ModuleTransitionState::Observing { .. }
            | ModuleTransitionState::PointOfNoReturn { .. } => {
                self.advance_revision()?;
                self.checkpoint.state = ModuleTransitionState::Converged { finalized_at: now };
                self.checkpoint.updated_at = now;
                Ok(())
            }
            _ => Err(TransitionCoordinatorError::InvalidStateTransition {
                from: self.checkpoint.state.name().to_string(),
                to: "converged".to_string(),
            }),
        }
    }

    /// Stops automatic transition action when an automatic actor cannot
    /// safely complete the required recovery command. The state deliberately
    /// does not claim that serving traffic returned to the predecessor or
    /// that the candidate stopped serving.
    /// An irreversible checkpoint must retain its forward-only state.
    pub fn require_intervention(
        &mut self,
        failure_reason: String,
    ) -> Result<(), TransitionCoordinatorError> {
        self.ensure_active()?;
        self.ensure_before_point_of_no_return()?;
        self.advance_revision()?;
        self.checkpoint.state = ModuleTransitionState::InterventionRequired { failure_reason };
        self.checkpoint.updated_at = Utc::now();
        Ok(())
    }

    fn advance_revision(&mut self) -> Result<(), TransitionCoordinatorError> {
        // The durable checkpoint store represents revisions as positive i64.
        // Refuse both invalid input and exhaustion before changing the state.
        let current = self.checkpoint.revision;
        let next = current
            .checked_add(1)
            .filter(|next| current != 0 && i64::try_from(*next).is_ok())
            .ok_or(TransitionCoordinatorError::CheckpointRevisionExhausted(
                current,
            ))?;
        self.checkpoint.revision = next;
        Ok(())
    }

    fn ensure_before_point_of_no_return(&self) -> Result<(), TransitionCoordinatorError> {
        if let ModuleTransitionState::PointOfNoReturn { reason, .. } = &self.checkpoint.state {
            return Err(TransitionCoordinatorError::PastPointOfNoReturn(
                self.checkpoint.operation_id,
                reason.clone(),
            ));
        }
        Ok(())
    }

    fn ensure_active(&self) -> Result<(), TransitionCoordinatorError> {
        if self.checkpoint.state.is_terminal() {
            Err(TransitionCoordinatorError::OperationAlreadyTerminal(
                self.checkpoint.state.name().to_string(),
            ))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_preflight_receipt(operation_id: Uuid, is_safe: bool) -> MigrationPreflightReceipt {
        MigrationPreflightReceipt {
            operation_id,
            module_slug: "orders".to_string(),
            mode: if is_safe {
                UpdateMode::Automatic
            } else {
                UpdateMode::Maintenance
            },
            source_schema_digest: "sha256:source".to_string(),
            target_schema_digest: "sha256:target".to_string(),
            migration_plan_digest: "sha256:plan".to_string(),
            migration_safety: if is_safe {
                rustok_core::MigrationSafetyAssessment::AdditiveSafe
            } else {
                rustok_core::MigrationSafetyAssessment::MaintenanceRequired {
                    reasons: vec![],
                    locks_table: true,
                    is_destructive: true,
                }
            },
            settings_guard_installed: is_safe,
            evaluated_at: Utc::now(),
            denial_reasons: if is_safe {
                vec![]
            } else {
                vec!["Destructive table drop".to_string()]
            },
        }
    }

    #[test]
    fn invalid_observation_windows_and_exhausted_revisions_leave_checkpoint_unchanged() {
        let registry = SecurityEpochRegistry::new();
        let operation_id = Uuid::new_v4();
        let mut coordinator = ModuleTransitionCoordinator::start_transition(
            StartTransitionInput {
                operation_id,
                module_slug: "orders".into(),
                tenant_id: None,
                predecessor_digest: None,
                candidate_digest: "sha256:candidate".into(),
                affected_nodes: vec![],
                preflight_receipt: dummy_preflight_receipt(operation_id, true),
                requested_mode: UpdateMode::Automatic,
            },
            &registry,
        )
        .unwrap();

        for revision in [0, i64::MAX as u64, u64::MAX] {
            let mut checkpoint = coordinator.checkpoint().clone();
            checkpoint.revision = revision;
            let mut exhausted = ModuleTransitionCoordinator::new(checkpoint.clone());
            assert_eq!(
                exhausted.advance_to_prestaging(&registry),
                Err(TransitionCoordinatorError::CheckpointRevisionExhausted(
                    revision
                ))
            );
            assert_eq!(exhausted.checkpoint(), &checkpoint);
        }

        coordinator.advance_to_prestaging(&registry).unwrap();
        let checkpoint = coordinator.checkpoint().clone();
        for duration in [
            Duration::ZERO,
            Duration::from_secs(7 * 24 * 60 * 60 + 1),
            Duration::MAX,
        ] {
            assert_eq!(
                coordinator.advance_to_activating(&registry, duration),
                Err(TransitionCoordinatorError::InvalidObservationDuration)
            );
            assert_eq!(coordinator.checkpoint(), &checkpoint);
        }
        coordinator
            .advance_to_activating(&registry, Duration::from_secs(7 * 24 * 60 * 60))
            .unwrap();
        assert!(matches!(
            coordinator.state(),
            ModuleTransitionState::Observing { .. }
        ));
    }

    #[test]
    fn test_happy_path_transition_convergence() {
        let registry = SecurityEpochRegistry::new();
        let operation_id = Uuid::new_v4();
        let input = StartTransitionInput {
            operation_id,
            module_slug: "orders".to_string(),
            tenant_id: None,
            predecessor_digest: Some("sha256:v1".to_string()),
            candidate_digest: "sha256:v2".to_string(),
            affected_nodes: vec!["node-1".to_string()],
            preflight_receipt: dummy_preflight_receipt(operation_id, true),
            requested_mode: UpdateMode::Automatic,
        };

        let mut coordinator =
            ModuleTransitionCoordinator::start_transition(input, &registry).unwrap();
        assert_eq!(coordinator.state(), &ModuleTransitionState::Fenced);

        coordinator.advance_to_prestaging(&registry).unwrap();
        assert_eq!(coordinator.state(), &ModuleTransitionState::PreStaging);

        coordinator
            .advance_to_activating(&registry, Duration::from_secs(60))
            .unwrap();
        assert!(matches!(
            coordinator.state(),
            ModuleTransitionState::Observing { .. }
        ));

        let ModuleTransitionState::Observing { timeout_at } = coordinator.state() else {
            panic!("expected observation window");
        };
        let deadline = *timeout_at;
        let mut expired = ModuleTransitionCoordinator::new(coordinator.checkpoint().clone());
        assert_eq!(
            expired.finalize_convergence_at(&registry, deadline),
            Err(TransitionCoordinatorError::ObservationWindowElapsed)
        );
        assert_eq!(expired.checkpoint(), coordinator.checkpoint());
        coordinator
            .finalize_convergence_at(&registry, deadline - chrono::Duration::milliseconds(1))
            .unwrap();
        assert!(matches!(
            coordinator.state(),
            ModuleTransitionState::Converged { .. }
        ));
        assert!(coordinator.state().is_terminal());
    }

    #[test]
    fn test_single_attempt_recovery_invariant_and_oscillation_protection() {
        let registry = SecurityEpochRegistry::new();
        let operation_id = Uuid::new_v4();
        let input = StartTransitionInput {
            operation_id,
            module_slug: "orders".to_string(),
            tenant_id: None,
            predecessor_digest: Some("sha256:v1".to_string()),
            candidate_digest: "sha256:v2_faulty".to_string(),
            affected_nodes: vec!["node-1".to_string()],
            preflight_receipt: dummy_preflight_receipt(operation_id, true),
            requested_mode: UpdateMode::Automatic,
        };

        let mut coordinator =
            ModuleTransitionCoordinator::start_transition(input, &registry).unwrap();
        coordinator.advance_to_prestaging(&registry).unwrap();
        coordinator
            .advance_to_activating(&registry, Duration::from_secs(60))
            .unwrap();

        // 1. Candidate fails on node -> automatic recovery attempt 1 succeeds!
        coordinator
            .record_predecessor_recovery("Node watchdog: Candidate process crashed".to_string())
            .unwrap();
        assert!(matches!(
            coordinator.state(),
            ModuleTransitionState::RecoveredToPredecessor { .. }
        ));
        assert_eq!(coordinator.checkpoint().recovery_attempt_count, 1);

        // 2. Subsequent failure signal triggers -> must be rejected by terminal check
        let second_trigger =
            coordinator.record_predecessor_recovery("Second failure signal".to_string());
        assert!(second_trigger.is_err());
    }

    #[test]
    fn intervention_required_allows_one_explicit_operator_recovery() {
        let registry = SecurityEpochRegistry::new();
        let operation_id = Uuid::new_v4();
        let input = StartTransitionInput {
            operation_id,
            module_slug: "orders".to_string(),
            tenant_id: None,
            predecessor_digest: Some("sha256:v1".to_string()),
            candidate_digest: "sha256:v2".to_string(),
            affected_nodes: vec!["node-1".to_string()],
            preflight_receipt: dummy_preflight_receipt(operation_id, true),
            requested_mode: UpdateMode::Automatic,
        };

        let mut coordinator =
            ModuleTransitionCoordinator::start_transition(input, &registry).unwrap();
        coordinator.advance_to_prestaging(&registry).unwrap();
        coordinator
            .advance_to_activating(&registry, Duration::from_secs(60))
            .unwrap();
        coordinator
            .require_intervention("observation window elapsed".to_string())
            .unwrap();
        assert!(matches!(
            coordinator.state(),
            ModuleTransitionState::InterventionRequired { .. }
        ));
        assert!(coordinator.state().is_terminal());
        assert!(coordinator.state().requires_operator_attention());
        assert!(coordinator.state().is_unresolved());

        coordinator
            .record_predecessor_recovery("operator restored the predecessor".to_string())
            .unwrap();
        assert!(matches!(
            coordinator.state(),
            ModuleTransitionState::RecoveredToPredecessor { .. }
        ));
        assert_eq!(coordinator.checkpoint().recovery_attempt_count, 1);
    }

    #[test]
    fn test_security_epoch_preemption_blocks_activation() {
        let mut registry = SecurityEpochRegistry::new();
        let operation_id = Uuid::new_v4();
        let input = StartTransitionInput {
            operation_id,
            module_slug: "orders".to_string(),
            tenant_id: None,
            predecessor_digest: Some("sha256:v1".to_string()),
            candidate_digest: "sha256:v2".to_string(),
            affected_nodes: vec!["node-1".to_string()],
            preflight_receipt: dummy_preflight_receipt(operation_id, true),
            requested_mode: UpdateMode::Automatic,
        };

        let mut coordinator =
            ModuleTransitionCoordinator::start_transition(input, &registry).unwrap();
        coordinator.advance_to_prestaging(&registry).unwrap();

        // Global quarantine event advances security epoch!
        registry
            .advance_epoch("Global security quarantine on supply-chain artifact")
            .unwrap();

        // Activation attempt must fail closed due to stale epoch!
        let activation_result =
            coordinator.advance_to_activating(&registry, Duration::from_secs(60));
        assert!(activation_result.is_err());
    }

    #[test]
    fn test_predecessor_retention_hold_revalidation() {
        let registry = SecurityEpochRegistry::new();
        let operation_id = Uuid::new_v4();
        let input = StartTransitionInput {
            operation_id,
            module_slug: "orders".to_string(),
            tenant_id: None,
            predecessor_digest: Some("sha256:predecessor_v1".to_string()),
            candidate_digest: "sha256:candidate_v2".to_string(),
            affected_nodes: vec!["node-1".to_string()],
            preflight_receipt: dummy_preflight_receipt(operation_id, true),
            requested_mode: UpdateMode::Automatic,
        };

        let mut coordinator =
            ModuleTransitionCoordinator::start_transition(input, &registry).unwrap();
        coordinator.advance_to_prestaging(&registry).unwrap();

        // 1. Attempt activation with an empty retention ledger -> MUST fail with PredecessorRetentionMissing
        let mut empty_ledger = RetentionHoldLedger::new();
        let err = coordinator
            .advance_to_activating_with_ledger(
                &registry,
                Some(&empty_ledger),
                Duration::from_secs(60),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            TransitionCoordinatorError::PredecessorRetentionMissing(digest) if digest == "sha256:predecessor_v1"
        ));

        // 2. Place an active rollout retention hold protecting predecessor payload
        empty_ledger.place_hold(
            RetentionTarget::AdmittedPayloadCas {
                digest: "sha256:predecessor_v1".to_string(),
            },
            crate::RetentionHoldKind::ActiveRolloutWindow {
                operation_id: coordinator.checkpoint().operation_id,
                expires_at: Utc::now() + chrono::Duration::seconds(300),
            },
        );

        // 3. Activation must now succeed
        coordinator
            .advance_to_activating_with_ledger(
                &registry,
                Some(&empty_ledger),
                Duration::from_secs(60),
            )
            .unwrap();
        assert!(matches!(
            coordinator.state(),
            ModuleTransitionState::Observing { .. }
        ));
    }
}
