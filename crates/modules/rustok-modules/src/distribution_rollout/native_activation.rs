//! Owner-only promotion of one live native serving bridge. The normal
//! assignment workflow and its preparation-only successor scope are unchanged.
use super::native_drain::{
    NativeDrainHeads, load_native_drain_plan, load_stopped_recovery_drain_plan,
    lock_native_drain_heads, native_drain_transaction, read_recovery_journal,
};
use super::native_serving::{
    ServingPurpose, StoredServingLease, current_serving_time_for, fresh_observation,
    load_serving_lease,
};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeActivationCommand {
    pub rollout_id: Uuid,
    pub lease_key: Uuid,
    pub expected_generation: u64,
    pub node_id: String,
    pub artifact_digest: String,
    pub expires_at: DateTime<Utc>,
    pub expected_observation_digest: String,
    /// If the bridge was admitted with degraded readiness, the separate
    /// activation decision must explicitly allow that same policy.
    #[serde(default)]
    pub allow_degraded: bool,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModuleStaticNativeActivationPlan {
    pub lease: ModuleStaticNativeServingLease,
    pub executor_id: Uuid,
    pub observation_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeActivationReceipt {
    pub rollout_id: Uuid,
    pub lease_key: Uuid,
    pub activation_generation: u64,
    pub rollout_state_revision: u64,
    pub observation_revision: u64,
    pub release_state_revision: u64,
    pub activated_at: DateTime<Utc>,
    pub created: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NativeActivation {
    pub(super) receipt: ModuleStaticNativeActivationReceipt,
    intent_key: Uuid,
    request_digest: String,
    continuity_digest: String,
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    /// Obtain a fresh generation after an observed renewal. Generation one
    /// still does not prove the serving handoff completed.
    pub async fn inspect_native_activation(
        &self,
        rollout_id: Uuid,
        lease_key: Uuid,
    ) -> Result<ModuleStaticNativeActivationPlan, ModuleStaticDistributionRolloutError> {
        self.inspect_activation_for(rollout_id, lease_key, ServingPurpose::Update)
            .await
    }

    /// Only a renewed and host-acknowledged Recovery lease may be reviewed
    /// for permanent selection of the retained distribution.
    pub async fn inspect_native_recovery_activation(
        &self,
        rollout_id: Uuid,
        lease_key: Uuid,
    ) -> Result<ModuleStaticNativeActivationPlan, ModuleStaticDistributionRolloutError> {
        self.inspect_activation_for(rollout_id, lease_key, ServingPurpose::Recovery)
            .await
    }

    async fn inspect_activation_for(
        &self,
        rollout_id: Uuid,
        lease_key: Uuid,
        purpose: ServingPurpose,
    ) -> Result<ModuleStaticNativeActivationPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let serving = load_serving_lease(&tx, rollout_id, lease_key)
            .await?
            .ok_or_else(denied)?;
        require_pre_activation(&tx, &heads, &serving, purpose).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleStaticNativeActivationPlan {
            lease: serving.lease,
            executor_id: serving.executor_id,
            observation_digest: serving.last_observation_digest,
        })
    }

    /// Commit assignment, observed rollout, activated release, and continuity
    /// together under the canonical epoch/release/rollout locks. No new
    /// assignment claim or additional lease generation is issued.
    pub async fn activate_native_serving(
        &self,
        command: ModuleStaticNativeActivationCommand,
    ) -> Result<ModuleStaticNativeActivationReceipt, ModuleStaticDistributionRolloutError> {
        self.activate_serving_for(command, ServingPurpose::Update)
            .await
    }

    /// Permanently select the exact eligible retained release, not another
    /// admitted release. Only the Recovery-specific serving owner and signer
    /// can cross this boundary; no schema or backup restore takes place here.
    pub async fn activate_native_recovery_serving(
        &self,
        command: ModuleStaticNativeActivationCommand,
    ) -> Result<ModuleStaticNativeActivationReceipt, ModuleStaticDistributionRolloutError> {
        self.activate_serving_for(command, ServingPurpose::Recovery)
            .await
    }

    async fn activate_serving_for(
        &self,
        command: ModuleStaticNativeActivationCommand,
        purpose: ServingPurpose,
    ) -> Result<ModuleStaticNativeActivationReceipt, ModuleStaticDistributionRolloutError> {
        if command.rollout_id.is_nil()
            || command.lease_key.is_nil()
            || command.expected_generation < 2
            || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
            || !valid_digest(&command.artifact_digest)
            || !valid_digest(&command.expected_observation_digest)
            || command.context.tenant_id.is_some()
            || command.context.validate().is_err()
            || command.context.idempotency_key == command.lease_key
            || (purpose == ServingPurpose::Recovery && command.allow_degraded)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        // Unlike generic lifecycle retry identity this independently signed
        // activation must bind its full original actor/trace/correlation.
        let request_digest = match purpose {
            ServingPurpose::Update => digest_json(&command),
            ServingPurpose::Recovery => digest_json(&(
                "rustok.static_distribution.native_recovery_activation",
                &command,
            )),
        }
        .map_err(promotion_error)?;
        let tx = native_drain_transaction(&self.db).await?;
        // Operator authorization precedes the canonical owner lock chain.
        self.authorize_activation_intent(&tx, &command, purpose)
            .await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let serving = load_serving_lease(&tx, command.rollout_id, command.lease_key)
            .await?
            .ok_or_else(denied)?;
        if let Some(mut prior) = load_native_activation(&tx, command.rollout_id).await? {
            if prior.intent_key != command.context.idempotency_key
                || prior.request_digest != request_digest
                || prior.receipt.lease_key != command.lease_key
                || prior.receipt.activation_generation != command.expected_generation
            {
                return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
            }
            self.authorize_activation_intent(&tx, &command, purpose)
                .await?;
            if current_serving_time_for(&tx, &heads, &serving, purpose).await? >= command.expires_at
            {
                return Err(denied());
            }
            prior.receipt.created = false;
            tx.commit().await.map_err(store_error)?;
            return Ok(prior.receipt);
        }
        let now = require_pre_activation(&tx, &heads, &serving, purpose).await?;
        if now >= command.expires_at || command.expires_at > serving.lease.expires_at {
            return Err(denied());
        }
        if serving.lease.bridge.approved_readiness_status
            == ModuleStaticNativeReadinessStatus::Degraded
            && !command.allow_degraded
        {
            return Err(denied());
        }
        if serving.lease.bridge.boot.node_id != command.node_id
            || serving.lease.bridge.boot.artifact_digest != command.artifact_digest
            || serving.lease.generation != command.expected_generation
            || serving.last_observation_digest != command.expected_observation_digest
        {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        let bridge = &serving.lease.bridge;
        let drain_plan = match purpose {
            ServingPurpose::Update => {
                load_native_drain_plan(&tx, &heads, command.rollout_id, &bridge.boot.node_id, false)
                    .await?
            }
            ServingPurpose::Recovery => {
                load_stopped_recovery_drain_plan(
                    &tx,
                    &heads,
                    command.rollout_id,
                    &bridge.boot.node_id,
                )
                .await?
            }
        };
        let candidate = &drain_plan.candidate;
        let predecessor = &drain_plan.predecessor;
        let [assignment] = candidate.assignments.as_slice() else {
            return Err(denied());
        };
        if assignment.active_claim_id.is_some()
            || assignment.claimed_by_agent.is_some()
            || assignment.claim_expires_at.is_some()
            || heads.release_state.active_release_id != Some(predecessor.distribution_release_id)
        {
            return Err(denied());
        }
        let observation_revision = assignment
            .observation_revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
        let rollout_state_revision = heads
            .state
            .revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
        // Capture the verified live recovery journal before mutating either
        // head. The post-write continuity read must match it exactly.
        let recovery_journal = if purpose == ServingPurpose::Recovery {
            validate_recovery_lineage(&tx, candidate).await?;
            let journal = read_recovery_journal(&tx).await?;
            if current_serving_time_for(&tx, &heads, &serving, purpose).await? >= command.expires_at
            {
                return Err(denied());
            }
            Some(journal)
        } else {
            None
        };
        let release_state_revision = match purpose {
            ServingPurpose::Update => {
                crate::distribution_release::commit_admitted_release(
                    &tx,
                    candidate.release_state_revision_at_request,
                    Some(predecessor.distribution_release_id),
                    candidate.distribution_release_id,
                )
                .await
            }
            ServingPurpose::Recovery => {
                crate::distribution_release::commit_recovery_release(
                    &tx,
                    candidate.release_state_revision_at_request,
                    predecessor.distribution_release_id,
                    candidate.distribution_release_id,
                )
                .await
            }
        }
        .map_err(release_error)?;
        observe_serving_assignment(
            &tx,
            candidate,
            assignment,
            &serving,
            observation_revision,
            now,
        )
        .await?;
        update_rollout_status(
            &tx,
            candidate.rollout_id,
            ModuleStaticDistributionRolloutStatus::Preparing,
            ModuleStaticDistributionRolloutStatus::Converged,
            None,
        )
        .await?;
        supersede_rollout(&tx, predecessor.rollout_id).await?;
        advance_rollout_state(
            &tx,
            heads.state.revision,
            rollout_state_revision,
            Some(candidate.rollout_id),
            Some(candidate.rollout_id),
        )
        .await?;

        let after = lock_native_drain_heads(&tx).await?;
        let activated = load_rollout(&tx, candidate.rollout_id, true).await?;
        // The durable public projection and the raw observed-release columns
        // must both describe the exact assignment just advanced.
        let mut expected = candidate.clone();
        expected.status = ModuleStaticDistributionRolloutStatus::Converged;
        let [expected_assignment] = expected.assignments.as_mut_slice() else {
            return Err(denied());
        };
        expected_assignment.phase = ModuleReconciliationPhase::Active;
        expected_assignment.observation_revision = observation_revision;
        expected_assignment.reported_by = Some(serving.executor_id.to_string());
        expected_assignment.last_report_digest = Some(serving.last_observation_digest.clone());
        expected_assignment.health_evidence = Some(ModuleReconciliationEvidence {
            reference: format!("native-serving:{}", serving.lease.lease_key),
            digest: serving.last_observation_digest.clone(),
        });
        if activated != expected
            || after.state.converged_id() != Some(candidate.rollout_id)
            || after.state.revision != rollout_state_revision
            || after.release_state.revision != release_state_revision
            || after.security_epoch != heads.security_epoch
        {
            return Err(denied());
        }
        verify_observed_release(&tx, &activated).await?;
        let continuity_digest = continuity_digest(
            &after,
            after.state.revision,
            &activated,
            &serving,
            purpose,
            recovery_journal.as_deref(),
        )?;
        let receipt = ModuleStaticNativeActivationReceipt {
            rollout_id: candidate.rollout_id,
            lease_key: serving.lease.lease_key,
            activation_generation: serving.lease.generation,
            rollout_state_revision,
            observation_revision,
            release_state_revision,
            activated_at: now,
            created: true,
        };
        persist_activation(
            &tx,
            &receipt,
            command.context.idempotency_key,
            &request_digest,
            &continuity_digest,
        )
        .await?;
        let release_event = match purpose {
            ServingPurpose::Update => DomainEvent::ModuleStaticDistributionReleaseActivated {
                distribution_release_id: candidate.distribution_release_id,
                predecessor_release_id: Some(predecessor.distribution_release_id),
                rollout_id: candidate.rollout_id,
                release_state_revision,
            },
            ServingPurpose::Recovery => DomainEvent::ModuleStaticDistributionRecoveryConverged {
                rollout_id: candidate.rollout_id,
                from_release_id: predecessor.distribution_release_id,
                target_release_id: candidate.distribution_release_id,
                release_state_revision,
                rollout_state_revision,
            },
        };
        for event in [
            release_event,
            DomainEvent::ModuleStaticDistributionAssignmentObserved {
                rollout_id: candidate.rollout_id,
                node_id: bridge.boot.node_id.clone(),
                role: assignment.role.as_str().into(),
                candidate_artifact_digest: bridge.boot.artifact_digest.clone(),
                reporter_id: serving.executor_id.to_string(),
                observation_revision,
                phase: ModuleReconciliationPhase::Active.as_str().into(),
                report_digest: serving.last_observation_digest.clone(),
            },
            DomainEvent::ModuleStaticDistributionRolloutStatusChanged {
                rollout_id: candidate.rollout_id,
                distribution_release_id: candidate.distribution_release_id,
                rollout_revision: candidate.rollout_revision,
                rollout_state_revision,
                status: ModuleStaticDistributionRolloutStatus::Converged
                    .as_str()
                    .into(),
                observed_rollout_id: Some(candidate.rollout_id),
                failure_code: None,
            },
        ] {
            self.infrastructure
                .write_event(
                    &tx,
                    self.infrastructure
                        .event_envelope_for_command(&command.context, event),
                )
                .await
                .map_err(store_error)?;
        }
        // The authority, exact activation marker, assignment observation,
        // both release/rollout heads and original live lease must still be
        // current after the final transactional event has been appended.
        self.authorize_activation_intent(&tx, &command, purpose)
            .await?;
        let persisted = load_native_activation(&tx, candidate.rollout_id)
            .await?
            .ok_or_else(denied)?;
        if persisted
            != (NativeActivation {
                receipt: ModuleStaticNativeActivationReceipt {
                    created: false,
                    ..receipt.clone()
                },
                intent_key: command.context.idempotency_key,
                request_digest,
                continuity_digest,
            })
        {
            return Err(denied());
        }
        let current = load_serving_lease(&tx, command.rollout_id, command.lease_key)
            .await?
            .ok_or_else(denied)?;
        if current != serving {
            return Err(denied());
        }
        let final_heads = lock_native_drain_heads(&tx).await?;
        if final_heads.state.converged_id() != Some(candidate.rollout_id)
            || final_heads.state.revision != rollout_state_revision
            || final_heads.release_state.revision != release_state_revision
            || final_heads.security_epoch != heads.security_epoch
            || load_rollout(&tx, predecessor.rollout_id, true)
                .await?
                .status
                != ModuleStaticDistributionRolloutStatus::Superseded
            || load_release_record(&tx, predecessor.distribution_release_id, true)
                .await
                .map_err(release_error)?
                .status
                != ModuleStaticDistributionReleaseStatus::Superseded
        {
            return Err(denied());
        }
        let end = current_serving_time_for(&tx, &final_heads, &current, purpose).await?;
        if !fresh_observation(serving.observed_at, end) || end >= command.expires_at {
            return Err(denied());
        }
        tx.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    async fn authorize_activation_intent(
        &self,
        tx: &DatabaseTransaction,
        command: &ModuleStaticNativeActivationCommand,
        purpose: ServingPurpose,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        match purpose {
            ServingPurpose::Update => {
                self.authorizer
                    .authorize_native_activation_intent(tx, command)
                    .await
            }
            ServingPurpose::Recovery => {
                self.authorizer
                    .authorize_native_recovery_activation_intent(tx, command)
                    .await
            }
        }
    }
}

async fn require_pre_activation(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    serving: &StoredServingLease,
    purpose: ServingPurpose,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    if heads.state.observed_id == Some(serving.lease.bridge.boot.rollout_id)
        || !serving.activation_continuity
        || serving.lease.generation < 2
        || !valid_digest(&serving.last_observation_digest)
    {
        return Err(denied());
    }
    let now = current_serving_time_for(tx, heads, serving, purpose).await?;
    if !fresh_observation(serving.observed_at, now) {
        return Err(denied());
    }
    Ok(now)
}

// An Active successor does not acquire the ordinary assignment claim.
// The original bridge and its separate live lease remain its only authority.
async fn observe_serving_assignment(
    tx: &DatabaseTransaction,
    rollout: &ModuleStaticDistributionRollout,
    assignment: &ModuleStaticDistributionRolloutAssignment,
    serving: &StoredServingLease,
    observation_revision: u64,
    now: DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let p = |n| backend.placeholder(n);
    let updated = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_rollout_assignments
            SET observation_revision = {}, phase = 'active', observed_release_id = {},
                observed_release_revision = {}, observed_composition_revision = {},
                observed_composition_digest = {}, observed_bundle_root_digest = {},
                observed_role_set_digest = {}, observed_policy_revision = {},
                observed_executor_mode = 'static_native', health_evidence_reference = {},
                health_evidence_digest = {}, reported_by = {}, last_report_digest = {},
                first_reported_at = COALESCE(first_reported_at, {}), last_reported_at = {},
                failure_code = NULL, failure_detail = NULL
            WHERE rollout_id = {} AND node_id = {} AND role = 'monolith'
                AND observation_revision = {} AND phase = 'prepared' AND active_claim_id IS NULL
                AND claimed_by_agent IS NULL AND claim_expires_at IS NULL",
                p(1),
                p(2),
                p(3),
                p(4),
                p(5),
                p(6),
                p(7),
                p(8),
                p(9),
                p(10),
                p(11),
                p(12),
                p(13),
                p(14),
                p(15),
                p(16),
                p(17)
            ),
            vec![
                revision_value(observation_revision)?,
                backend.uuid_value(rollout.distribution_release_id),
                revision_value(rollout.distribution_release_revision)?,
                revision_value(rollout.composition_revision)?,
                rollout.composition_digest.clone().into(),
                rollout.bundle_root_digest.clone().into(),
                rollout.role_set_digest.clone().into(),
                rollout.policy_revision.clone().into(),
                format!("native-serving:{}", serving.lease.lease_key).into(),
                serving.last_observation_digest.clone().into(),
                serving.executor_id.to_string().into(),
                serving.last_observation_digest.clone().into(),
                backend.datetime_value(now),
                backend.datetime_value(now),
                backend.uuid_value(rollout.rollout_id),
                assignment.node_id.clone().into(),
                revision_value(assignment.observation_revision)?,
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(denied());
    }
    Ok(())
}

async fn verify_observed_release(
    tx: &DatabaseTransaction,
    rollout: &ModuleStaticDistributionRollout,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let [assignment] = rollout.assignments.as_slice() else {
        return Err(denied());
    };
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let p = |n| backend.placeholder(n);
    let exact = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_static_distribution_rollout_assignments
            WHERE rollout_id = {} AND node_id = {} AND role = 'monolith'
              AND phase = 'active' AND observation_revision = {}
              AND observed_release_id = {} AND observed_release_revision = {}
              AND observed_composition_revision = {} AND observed_composition_digest = {}
              AND observed_bundle_root_digest = {} AND observed_role_set_digest = {}
              AND observed_policy_revision = {} AND observed_executor_mode = 'static_native'",
                p(1),
                p(2),
                p(3),
                p(4),
                p(5),
                p(6),
                p(7),
                p(8),
                p(9),
                p(10)
            ),
            vec![
                backend.uuid_value(rollout.rollout_id),
                assignment.node_id.clone().into(),
                revision_value(assignment.observation_revision)?,
                backend.uuid_value(rollout.distribution_release_id),
                revision_value(rollout.distribution_release_revision)?,
                revision_value(rollout.composition_revision)?,
                rollout.composition_digest.clone().into(),
                rollout.bundle_root_digest.clone().into(),
                rollout.role_set_digest.clone().into(),
                rollout.policy_revision.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if exact.is_none() {
        return Err(denied());
    }
    Ok(())
}

/// Fingerprint of the activation revision and the immutable serving
/// identity. A later, authorized recovery preparation can advance only the
/// desired head; it cannot substitute for the activation that owns serving.
fn continuity_digest(
    heads: &NativeDrainHeads,
    activation_revision: u64,
    rollout: &ModuleStaticDistributionRollout,
    serving: &StoredServingLease,
    purpose: ServingPurpose,
    recovery_journal: Option<&[(String, i64)]>,
) -> Result<String, ModuleStaticDistributionRolloutError> {
    let [assignment] = rollout.assignments.as_slice() else {
        return Err(denied());
    };
    let bridge = &serving.lease.bridge;
    if bridge.boot.rollout_id != rollout.rollout_id
        || heads.state.observed_id != Some(rollout.rollout_id)
        || heads.release_state.active_release_id != Some(rollout.distribution_release_id)
        || rollout.status != ModuleStaticDistributionRolloutStatus::Converged
        || rollout.transition_kind != purpose.transition_kind()
        || rollout.predecessor_rollout_id.is_none()
        || rollout.failure.is_some()
        || assignment.phase != ModuleReconciliationPhase::Active
        || assignment.role != ModuleStaticDistributionRole::Monolith
        || assignment.node_id != bridge.boot.node_id
        || assignment.candidate_artifact_digest != bridge.boot.artifact_digest
        || assignment.active_claim_id.is_some()
        || assignment.claimed_by_agent.is_some()
        || assignment.claim_expires_at.is_some()
        || assignment.failure.is_some()
    {
        return Err(denied());
    }
    let identity = (
        "rustok.static_distribution.native_serving.activation",
        heads.security_epoch,
        activation_revision,
        heads.release_state.revision,
        rollout_work_identity(rollout),
        &rollout.topology_digest,
        assignment,
        bridge,
        serving.lease.lease_key,
        serving.executor_id,
    );
    match purpose {
        // The Update marker keeps the original durable digest format.
        ServingPurpose::Update => digest_json(&identity),
        ServingPurpose::Recovery => digest_json(&(
            "rustok.static_distribution.native_recovery_serving.activation",
            identity,
            recovery_journal.ok_or_else(denied)?,
            serving.recovery_authority_digest()?,
        )),
    }
    .map_err(promotion_error)
}

pub(super) async fn validate_serving_continuity(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    serving: &StoredServingLease,
    activation: &NativeActivation,
    lock_release: bool,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    validate_serving_continuity_inner(
        tx,
        heads,
        serving,
        activation,
        lock_release,
        false,
        ServingPurpose::Update,
    )
    .await
}

pub(super) async fn validate_recovery_serving_continuity(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    serving: &StoredServingLease,
    activation: &NativeActivation,
    lock_release: bool,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    validate_serving_continuity_inner(
        tx,
        heads,
        serving,
        activation,
        lock_release,
        false,
        ServingPurpose::Recovery,
    )
    .await
}

/// Historical validation for the exact stopped incumbent. This bypasses
/// only the stop latch, and never supplies serving authority.
pub(super) async fn validate_stopped_recovery_continuity(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    serving: &StoredServingLease,
    activation: &NativeActivation,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    validate_serving_continuity_inner(
        tx,
        heads,
        serving,
        activation,
        true,
        true,
        ServingPurpose::Update,
    )
    .await
}

async fn validate_serving_continuity_inner(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    serving: &StoredServingLease,
    activation: &NativeActivation,
    lock_release: bool,
    allow_recorded_exit: bool,
    purpose: ServingPurpose,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if activation.receipt.lease_key != serving.lease.lease_key
        || activation.receipt.activation_generation < 2
        || activation.receipt.release_state_revision != heads.release_state.revision
        || activation.receipt.activation_generation > serving.lease.generation
        || !serving.activation_continuity
    {
        return Err(denied());
    }
    let rollout = load_rollout(tx, activation.receipt.rollout_id, lock_release).await?;
    let release = load_release_record(tx, rollout.distribution_release_id, lock_release)
        .await
        .map_err(release_error)?;
    verify_observed_release(tx, &rollout).await?;
    let [assignment] = rollout.assignments.as_slice() else {
        return Err(denied());
    };
    let recovery_journal = if purpose == ServingPurpose::Recovery {
        validate_recovery_lineage_for(tx, &rollout, lock_release).await?;
        Some(read_recovery_journal(tx).await?)
    } else {
        None
    };
    if assignment.observation_revision != activation.receipt.observation_revision
        || !rollout_release_identity_valid(&rollout, &heads.release_state, &release, None)
        || !release.admission.admitted()
        || continuity_digest(
            heads,
            activation.receipt.rollout_state_revision,
            &rollout,
            serving,
            purpose,
            recovery_journal.as_deref(),
        )? != activation.continuity_digest
    {
        return Err(denied());
    }
    if heads.state.converged_id() == Some(rollout.rollout_id)
        && heads.state.revision == activation.receipt.rollout_state_revision
    {
        return Ok(());
    }
    if purpose == ServingPurpose::Recovery {
        // Only an observed Update has an automatic direct-predecessor
        // Recovery preparation path; Recovery is not recursively reversible.
        return Err(denied());
    }
    validate_recovery_preparation(
        tx,
        heads,
        &rollout,
        &release,
        activation,
        allow_recorded_exit,
    )
    .await
}

/// Staging rollback changes intent, not serving authority. Allow only the
/// immediate owner-written Recovery of the direct retained predecessor.
/// Do not admit the candidate to launch, workers or traffic here.
async fn validate_recovery_preparation(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    incumbent: &ModuleStaticDistributionRollout,
    incumbent_release: &ModuleStaticDistributionRelease,
    activation: &NativeActivation,
    allow_recorded_exit: bool,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let Some(candidate_id) = heads
        .state
        .desired_id
        .filter(|id| *id != incumbent.rollout_id)
    else {
        return Err(denied());
    };
    if activation.receipt.rollout_state_revision.checked_add(1) != Some(heads.state.revision) {
        return Err(denied());
    }
    let candidate = load_rollout(tx, candidate_id, false).await?;
    if candidate.transition_kind != ModuleStaticDistributionTransitionKind::Recovery
        || candidate.status != ModuleStaticDistributionRolloutStatus::Preparing
        || candidate.predecessor_rollout_id != Some(incumbent.rollout_id)
        || incumbent.rollout_revision.checked_add(1) != Some(candidate.rollout_revision)
        || candidate.topology_reference != incumbent.topology_reference
        || candidate.failure.is_some()
        || (!allow_recorded_exit
            && super::native_drain::native_predecessor_drain_recorded(tx, candidate_id).await?)
    {
        return Err(denied());
    }
    let retained = load_rollout(
        tx,
        incumbent.predecessor_rollout_id.ok_or_else(denied)?,
        false,
    )
    .await?;
    let ([old], [next], [previous]) = (
        incumbent.assignments.as_slice(),
        candidate.assignments.as_slice(),
        retained.assignments.as_slice(),
    ) else {
        return Err(denied());
    };
    if retained.status != ModuleStaticDistributionRolloutStatus::Superseded
        || candidate.distribution_release_id != retained.distribution_release_id
        || next.node_id != old.node_id
        || previous.node_id != old.node_id
        || next.role != old.role
        || previous.role != old.role
        || next.candidate_artifact_digest != previous.candidate_artifact_digest
        || old.predecessor_artifact_digest.as_deref()
            != Some(next.candidate_artifact_digest.as_str())
        || !matches!(
            next.phase,
            ModuleReconciliationPhase::Pending | ModuleReconciliationPhase::Prepared
        )
        || next.failure.is_some()
    {
        return Err(denied());
    }
    let target = load_release_record(tx, candidate.distribution_release_id, false)
        .await
        .map_err(release_error)?;
    if !target.admission.admitted()
        || !rollout_release_identity_valid(
            &candidate,
            &heads.release_state,
            &target,
            Some(incumbent_release),
        )
    {
        return Err(denied());
    }
    Ok(())
}

/// Installer observation must not present historical Active as a current
/// serving result. The legacy observation path has no activation marker.
pub(super) async fn has_current_activation_or_legacy_observation(
    tx: &DatabaseTransaction,
    rollout: &ModuleStaticDistributionRollout,
    state: ModuleDesiredObservedState,
    release_state: ModuleStaticDistributionReleaseState,
) -> Result<bool, ModuleStaticDistributionRolloutError> {
    let Some(activation) = load_native_activation(tx, rollout.rollout_id).await? else {
        return Ok(true);
    };
    let Some(serving) =
        load_serving_lease(tx, rollout.rollout_id, activation.receipt.lease_key).await?
    else {
        return Ok(false);
    };
    let heads = NativeDrainHeads {
        state,
        release_state,
        security_epoch: crate::SeaOrmSecurityEpochStore::load_registry(tx)
            .await
            .map_err(store_error)?
            .current_epoch()
            .value(),
    };
    let now = rollout_lease_database_now(tx).await?;
    if serving.lease.expires_at <= now || serving.lease.expires_at > serving.authorized_until {
        return Ok(false);
    }
    let validation = match rollout.transition_kind {
        ModuleStaticDistributionTransitionKind::Update => {
            validate_serving_continuity(tx, &heads, &serving, &activation, false).await
        }
        ModuleStaticDistributionTransitionKind::Recovery => {
            validate_recovery_serving_continuity(tx, &heads, &serving, &activation, false).await
        }
    };
    match validation {
        Ok(()) => Ok(rollout_lease_database_now(tx).await?.max(now) < serving.lease.expires_at),
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) async fn load_native_activation(
    tx: &DatabaseTransaction,
    rollout_id: Uuid,
) -> Result<Option<NativeActivation>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT lease_key, intent_key, request_digest, continuity_digest,
                activation_generation, rollout_state_revision, observation_revision,
                release_state_revision, activated_at FROM module_static_native_serving_activations
                WHERE rollout_id = {}",
                backend.placeholder(1)
            ),
            vec![backend.uuid_value(rollout_id)],
        ))
        .await
        .map_err(store_error)?;
    row.map(|row| {
        Ok(NativeActivation {
            receipt: ModuleStaticNativeActivationReceipt {
                rollout_id,
                lease_key: uuid_from_row(&row, "lease_key", backend).map_err(store_error)?,
                activation_generation: revision_from_row(&row, "activation_generation", false)?,
                rollout_state_revision: revision_from_row(&row, "rollout_state_revision", false)?,
                observation_revision: revision_from_row(&row, "observation_revision", false)?,
                release_state_revision: revision_from_row(&row, "release_state_revision", false)?,
                activated_at: backend
                    .datetime_from_row(&row, "activated_at")
                    .map_err(store_error)?,
                created: false,
            },
            intent_key: uuid_from_row(&row, "intent_key", backend).map_err(store_error)?,
            request_digest: row.try_get("", "request_digest").map_err(store_error)?,
            continuity_digest: row.try_get("", "continuity_digest").map_err(store_error)?,
        })
    })
    .transpose()
}

async fn persist_activation(
    tx: &DatabaseTransaction,
    receipt: &ModuleStaticNativeActivationReceipt,
    intent: Uuid,
    request: &str,
    continuity: &str,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let values = (1..=10)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let wrote = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_native_serving_activations (
            rollout_id, lease_key, intent_key, request_digest, continuity_digest,
            activation_generation, rollout_state_revision, observation_revision,
            release_state_revision, activated_at) VALUES ({values}) ON CONFLICT DO NOTHING"
            ),
            vec![
                backend.uuid_value(receipt.rollout_id),
                backend.uuid_value(receipt.lease_key),
                backend.uuid_value(intent),
                request.to_owned().into(),
                continuity.to_owned().into(),
                revision_value(receipt.activation_generation)?,
                revision_value(receipt.rollout_state_revision)?,
                revision_value(receipt.observation_revision)?,
                revision_value(receipt.release_state_revision)?,
                backend.datetime_value(receipt.activated_at),
            ],
        ))
        .await
        .map_err(store_error)?;
    if wrote.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(())
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native activation requires an exact live post-handoff serving observation".into(),
    )
}
