//! Owner journal for cold native monolith replacement. Recording an observed
//! clean exit is deliberately not a worker/traffic admission decision.
use super::native_activation::load_native_activation;
use super::native_serving::{StoredServingLease, current_serving_time, load_serving_lease};
use super::*;

const NATIVE_DRAIN_DISPATCH_SECONDS: i64 = 15;
const NATIVE_DRAIN_DECISION_SECONDS: i64 = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeDrainClaimCommand {
    pub predecessor_rollout_id: Uuid,
    /// Generated once by the supervisor; not a rollout or operator ID.
    pub dispatch_key: Uuid,
    /// Only the transport supplies the authenticated node and principal.
    pub node_id: String,
    pub actor_id: Uuid,
}

/// Short exclusive dispatch of an already-authorized stop. The snapshots
/// omit lease credentials and contain only this node's monolith.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeDrainWorkItem {
    pub dispatch_key: Uuid,
    pub rollout_state_revision: u64,
    pub candidate: ModuleStaticDistributionRollout,
    pub predecessor: ModuleStaticDistributionRollout,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub trace_id: String,
    pub correlation_id: Uuid,
}

impl ModuleStaticNativeDrainWorkItem {
    pub fn remaining_window(&self) -> Option<std::time::Duration> {
        let remaining = (self.expires_at - self.issued_at).to_std().ok()?;
        (!remaining.is_zero()
            && remaining <= std::time::Duration::from_secs(NATIVE_DRAIN_DISPATCH_SECONDS as u64))
        .then_some(remaining)
    }
}

/// Recovery binds the stop to the live incumbent boot, not an Update lease
/// or a locally chosen PID. It grants no exit, launch, or ingress authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeRecoveryDrainWorkItem {
    pub work: ModuleStaticNativeDrainWorkItem,
    pub predecessor_pid: u32,
}

/// Host-only identity of an exact, currently eligible maintenance action.
/// Inspecting it does not authorize stopping a process.
#[derive(Debug)]
pub struct ModuleStaticNativeDrainPlan {
    pub rollout_state_revision: u64,
    pub plan_digest: String,
    /// Present for Recovery: the PID from the incumbent's exact serving boot.
    pub predecessor_pid: Option<u32>,
    pub candidate: ModuleStaticDistributionRollout,
    pub predecessor: ModuleStaticDistributionRollout,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeDrainAuthorizationCommand {
    pub rollout_id: Uuid,
    pub node_id: String,
    pub expected_plan_digest: String,
    pub maintenance_evidence_digest: String,
    pub expires_at: DateTime<Utc>,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativePredecessorDrainCommand {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub node_id: String,
    pub expected_rollout_state_revision: u64,
    pub candidate_observation_revision: u64,
    pub predecessor_observation_revision: u64,
    pub candidate_artifact_digest: String,
    pub predecessor_artifact_digest: String,
    pub predecessor_pid: u32,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativePredecessorDrainReceipt {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub node_id: String,
    pub idempotency_key: Uuid,
    pub evidence_digest: String,
}

/// Exact local clean-exit evidence. Authentication is supplied separately
/// by the controller; the body cannot select a node or actor identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeRecoveryExit {
    pub incumbent: ModuleStaticNativeLaunchBootReceipt,
    pub recovery_rollout_id: Uuid,
    pub recovery_dispatch_key: Uuid,
    pub retained_artifact_digest: String,
    pub rollout_state_revision: u64,
    pub candidate_observation_revision: u64,
    pub predecessor_observation_revision: u64,
    pub trace_id: String,
    pub correlation_id: Uuid,
}

impl ModuleStaticNativeDrainAuthorizationCommand {
    pub const MAX_LIFETIME_SECONDS: i64 = NATIVE_DRAIN_DECISION_SECONDS;
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    /// Observe exact owner facts to obtain an independent maintenance
    /// decision. The native agent and installer transports cannot call this
    /// operator-side inspection/authorization surface.
    pub async fn inspect_native_drain_plan(
        &self,
        rollout_id: Uuid,
        node_id: &str,
    ) -> Result<ModuleStaticNativeDrainPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let plan = load_native_drain_plan(&tx, &heads, rollout_id, node_id, true).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Persist one explicit maintenance decision for the byte-prepared
    /// candidate and its still-serving predecessor. This does not stop it
    /// or grant any executable assignment to the successor.
    pub async fn authorize_native_drain(
        &self,
        command: ModuleStaticNativeDrainAuthorizationCommand,
    ) -> Result<ModuleStaticNativeDrainPlan, ModuleStaticDistributionRolloutError> {
        validate_drain_authorization(&command)?;
        let tx = native_drain_transaction(&self.db).await?;
        self.authorizer
            .authorize_native_drain_intent(&tx, &command)
            .await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let plan =
            load_native_drain_plan(&tx, &heads, command.rollout_id, &command.node_id, true).await?;
        let stored_deadline = record_drain_authorization(&tx, &command, &plan).await?;
        self.authorizer
            .authorize_native_drain_intent(&tx, &command)
            .await?;
        let current =
            load_native_drain_plan(&tx, &heads, command.rollout_id, &command.node_id, true).await?;
        let (_, incumbent) =
            native_drain_assignments(&current.candidate, &current.predecessor, &command.node_id)?;
        if current.plan_digest != plan.plan_digest {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        let now =
            ensure_native_authorization_live(&tx, stored_deadline, NATIVE_DRAIN_DECISION_SECONDS)
                .await?;
        if incumbent
            .claim_expires_at
            .is_none_or(|deadline| deadline <= now)
        {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Inspect the retained, byte-prepared rollback target and its still-live
    /// incumbent. This yields no maintenance or execution authority.
    pub async fn inspect_native_recovery_drain_plan(
        &self,
        rollout_id: Uuid,
        node_id: &str,
    ) -> Result<ModuleStaticNativeDrainPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let plan = load_native_recovery_drain_plan(&tx, &heads, rollout_id, node_id).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Persist an operator decision independently of update maintenance.
    /// Existing update-only supervisor dispatch cannot consume this grant.
    pub async fn authorize_native_recovery_drain(
        &self,
        command: ModuleStaticNativeDrainAuthorizationCommand,
    ) -> Result<ModuleStaticNativeDrainPlan, ModuleStaticDistributionRolloutError> {
        validate_drain_authorization(&command)?;
        let tx = native_drain_transaction(&self.db).await?;
        self.authorizer
            .authorize_native_recovery_drain_intent(&tx, &command)
            .await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let plan =
            load_native_recovery_drain_plan(&tx, &heads, command.rollout_id, &command.node_id)
                .await?;
        let stored_deadline = record_drain_authorization(&tx, &command, &plan).await?;
        self.authorizer
            .authorize_native_recovery_drain_intent(&tx, &command)
            .await?;
        let (current, serving, _) = load_native_recovery_drain_context(
            &tx,
            &heads,
            command.rollout_id,
            &command.node_id,
            true,
        )
        .await?;
        if current.plan_digest != plan.plan_digest {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        let now =
            ensure_native_authorization_live(&tx, stored_deadline, NATIVE_DRAIN_DECISION_SECONDS)
                .await?;
        if serving.lease.expires_at <= now {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    pub(super) async fn claim_authenticated_native_drain(
        &self,
        command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<Option<ModuleStaticNativeDrainWorkItem>, ModuleStaticDistributionRolloutError> {
        if command.predecessor_rollout_id.is_nil()
            || command.dispatch_key.is_nil()
            || command.actor_id.is_nil()
            || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let mut work = claim_native_drain_with_heads(&tx, &heads, &command).await?;
        if let Some(work) = work.as_mut() {
            recheck_drain_dispatch(&tx, work).await?;
        }
        tx.commit().await.map_err(store_error)?;
        Ok(work)
    }

    pub(super) async fn claim_authenticated_native_recovery_drain(
        &self,
        command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<Option<ModuleStaticNativeRecoveryDrainWorkItem>, ModuleStaticDistributionRolloutError>
    {
        if command.predecessor_rollout_id.is_nil()
            || command.dispatch_key.is_nil()
            || command.actor_id.is_nil()
            || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let mut work = claim_native_recovery_drain_with_heads(&tx, &heads, &command).await?;
        if let Some(work) = work.as_mut() {
            recheck_drain_dispatch(&tx, &mut work.work).await?;
        }
        tx.commit().await.map_err(store_error)?;
        Ok(work)
    }

    /// Record only through the independently authenticated node-agent
    /// transport. A deployment/operator command is not supervisor evidence.
    pub(super) async fn record_authenticated_native_predecessor_drain(
        &self,
        command: ModuleStaticNativePredecessorDrainCommand,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        validate_command(&command)?;
        let digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        // An exact concurrent replay can have committed before the head
        // lock was acquired. Historical replies do not grant new authority.
        if already_recorded(&tx, &command, &digest).await? {
            let grant = load_authorization(&tx, command.rollout_id).await?;
            if !grant
                .as_ref()
                .is_some_and(|grant| dispatched_drain_context_matches(grant, &command))
            {
                return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
            }
            tx.commit().await.map_err(store_error)?;
            return Ok(receipt(command, digest));
        }
        let plan = load_native_drain_plan(&tx, &heads, command.rollout_id, &command.node_id, false)
            .await?;
        if plan.rollout_state_revision != command.expected_rollout_state_revision {
            return Err(ModuleStaticDistributionRolloutError::RevisionConflict {
                expected: command.expected_rollout_state_revision,
                current: plan.rollout_state_revision,
            });
        }
        if plan.predecessor.rollout_id != command.predecessor_rollout_id {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        let (candidate, old) =
            native_drain_assignments(&plan.candidate, &plan.predecessor, &command.node_id)?;
        validate_assignments(&command, candidate, old)?;
        let authorized = load_authorization(&tx, command.rollout_id).await?;
        if !authorized.is_some_and(|grant| {
            grant.plan_digest == plan.plan_digest
                && dispatched_drain_context_matches(&grant, &command)
        }) {
            return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "native predecessor exit has no matching dispatched maintenance decision".into(),
            ));
        }
        persist(&tx, &command, &digest).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(receipt(command, digest))
    }
    pub(super) async fn record_authenticated_native_recovery_drain(
        &self,
        exit: ModuleStaticNativeRecoveryExit,
        node_id: String,
        actor_id: Uuid,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        if exit.incumbent.node_id != node_id || actor_id.is_nil() {
            return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "Recovery exit does not match the authenticated node".into(),
            ));
        }
        let command = ModuleStaticNativePredecessorDrainCommand {
            rollout_id: exit.recovery_rollout_id,
            predecessor_rollout_id: exit.incumbent.rollout_id,
            node_id,
            expected_rollout_state_revision: exit.rollout_state_revision,
            candidate_observation_revision: exit.candidate_observation_revision,
            predecessor_observation_revision: exit.predecessor_observation_revision,
            candidate_artifact_digest: exit.retained_artifact_digest.clone(),
            predecessor_artifact_digest: exit.incumbent.artifact_digest.clone(),
            predecessor_pid: exit.incumbent.process_id,
            context: ModuleCommandContext {
                actor_id,
                tenant_id: None,
                trace_id: exit.trace_id.clone(),
                correlation_id: exit.correlation_id,
                idempotency_key: exit.recovery_dispatch_key,
            },
        };
        validate_command(&command)?;
        let digest = digest_json(&(
            "rustok.static_distribution.native_recovery_exit",
            &command,
            &exit,
        ))
        .map_err(promotion_error)?;
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        if already_recorded(&tx, &command, &digest).await? {
            let grant = load_authorization(&tx, command.rollout_id).await?;
            if !grant
                .as_ref()
                .is_some_and(|grant| dispatched_drain_context_matches(grant, &command))
            {
                return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
            }
            tx.commit().await.map_err(store_error)?;
            return Ok(receipt(command, digest));
        }
        let (plan, serving, _) = load_native_recovery_drain_context(
            &tx,
            &heads,
            command.rollout_id,
            &command.node_id,
            false,
        )
        .await?;
        let (next, old) =
            native_drain_assignments(&plan.candidate, &plan.predecessor, &command.node_id)?;
        if plan.rollout_state_revision != command.expected_rollout_state_revision
            || serving.lease.bridge.boot != exit.incumbent
            || next.observation_revision != command.candidate_observation_revision
            || old.observation_revision != command.predecessor_observation_revision
            || next.candidate_artifact_digest != command.candidate_artifact_digest
        {
            return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
        }
        let matching = load_authorization(&tx, command.rollout_id)
            .await?
            .is_some_and(|grant| {
                grant.plan_digest == plan.plan_digest
                    && dispatched_drain_context_matches(&grant, &command)
            });
        if !matching || serving.executor_id != actor_id {
            return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "Recovery exit does not match a dispatched stop for this executor".into(),
            ));
        }
        // Only evidence is persisted. No launch, health, or traffic decision
        // may be inferred from this receipt by the Update path.
        persist(&tx, &command, &digest).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(receipt(command, digest))
    }
}

pub(super) async fn native_drain_transaction(
    db: &DatabaseConnection,
) -> Result<DatabaseTransaction, ModuleStaticDistributionRolloutError> {
    let tx = crate::backend::begin_fenced_transaction(db)
        .await
        .map_err(store_error)?;
    crate::backend::set_platform_scope(&tx)
        .await
        .map_err(store_error)?;
    Ok(tx)
}

pub(super) struct NativeDrainHeads {
    pub(super) security_epoch: u64,
    pub(super) state: ModuleDesiredObservedState,
    pub(super) release_state: ModuleStaticDistributionReleaseState,
}

pub(super) async fn lock_native_drain_heads(
    tx: &DatabaseTransaction,
) -> Result<NativeDrainHeads, ModuleStaticDistributionRolloutError> {
    let security_epoch = crate::SeaOrmSecurityEpochStore::load_registry_for_commit(tx)
        .await
        .map_err(store_error)?
        .current_epoch()
        .value();
    let release_state = load_release_state(tx, true).await.map_err(release_error)?;
    let state = load_rollout_state(tx, true).await?;
    Ok(NativeDrainHeads {
        security_epoch,
        state,
        release_state,
    })
}

pub(super) async fn load_native_drain_plan(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    rollout_id: Uuid,
    node_id: &str,
    require_live_lease: bool,
) -> Result<ModuleStaticNativeDrainPlan, ModuleStaticDistributionRolloutError> {
    if rollout_id.is_nil() || !valid_text(node_id, MAX_NODE_ID_BYTES) {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let state = &heads.state;
    let predecessor_id = state
        .observed_id
        .filter(|id| *id != rollout_id && state.desired_id == Some(rollout_id))
        .ok_or(ModuleStaticDistributionRolloutError::StaleRollout)?;
    let candidate = load_rollout(tx, rollout_id, true).await?;
    let predecessor = load_rollout(tx, predecessor_id, true).await?;
    if candidate.status != ModuleStaticDistributionRolloutStatus::Preparing
        || candidate.transition_kind != ModuleStaticDistributionTransitionKind::Update
        || candidate.predecessor_rollout_id != Some(predecessor_id)
        || predecessor.status != ModuleStaticDistributionRolloutStatus::Converged
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
    }
    validate_rollout_release_identity(tx, &candidate).await?;
    validate_rollout_release_identity(tx, &predecessor).await?;
    let (next, old) = native_drain_assignments(&candidate, &predecessor, node_id)?;
    if next.phase != ModuleReconciliationPhase::Prepared
        || old.phase != ModuleReconciliationPhase::Active
        || next.predecessor_artifact_digest.as_deref()
            != Some(old.candidate_artifact_digest.as_str())
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
    }
    let claim_id = old
        .active_claim_id
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    if require_live_lease {
        let now = rollout_lease_database_now(tx).await?;
        if old
            .claim_expires_at
            .is_none_or(|expires_at| expires_at <= now)
        {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
    }
    // Lease expiry is mutable and is not part of the identity. The exact
    // confirmed exit must remain recordable even if its lease expires.
    let plan_digest = digest_json(&(
        "rustok.static_distribution.native_drain",
        state.revision,
        heads.security_epoch,
        rollout_work_identity(&candidate),
        rollout_work_identity(&predecessor),
        &candidate.topology_digest,
        &predecessor.topology_digest,
        node_id,
        next.observation_revision,
        &next.candidate_artifact_digest,
        old.observation_revision,
        &old.candidate_artifact_digest,
        claim_id,
    ))
    .map_err(promotion_error)?;
    Ok(ModuleStaticNativeDrainPlan {
        rollout_state_revision: state.revision,
        plan_digest,
        predecessor_pid: None,
        candidate,
        predecessor,
    })
}

async fn load_native_recovery_drain_plan(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    rollout_id: Uuid,
    node_id: &str,
) -> Result<ModuleStaticNativeDrainPlan, ModuleStaticDistributionRolloutError> {
    let (plan, _, _) =
        load_native_recovery_drain_context(tx, heads, rollout_id, node_id, true).await?;
    Ok(plan)
}

pub(super) async fn load_stopped_recovery_drain_plan(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    rollout_id: Uuid,
    node_id: &str,
) -> Result<ModuleStaticNativeDrainPlan, ModuleStaticDistributionRolloutError> {
    let (plan, _, _) =
        load_native_recovery_drain_context(tx, heads, rollout_id, node_id, false).await?;
    Ok(plan)
}

async fn load_native_recovery_drain_context(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    rollout_id: Uuid,
    node_id: &str,
    require_live_lease: bool,
) -> Result<
    (
        ModuleStaticNativeDrainPlan,
        StoredServingLease,
        DateTime<Utc>,
    ),
    ModuleStaticDistributionRolloutError,
> {
    if rollout_id.is_nil() || !valid_text(node_id, MAX_NODE_ID_BYTES) {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let predecessor_id = heads
        .state
        .observed_id
        .filter(|id| *id != rollout_id && heads.state.desired_id == Some(rollout_id))
        .ok_or(ModuleStaticDistributionRolloutError::StaleRollout)?;
    let candidate = load_rollout(tx, rollout_id, true).await?;
    let predecessor = load_rollout(tx, predecessor_id, true).await?;
    let (next, old) = native_drain_assignments(&candidate, &predecessor, node_id)?;
    if candidate.transition_kind != ModuleStaticDistributionTransitionKind::Recovery
        || candidate.status != ModuleStaticDistributionRolloutStatus::Preparing
        || next.phase != ModuleReconciliationPhase::Prepared
        || old.phase != ModuleReconciliationPhase::Active
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
    }
    let activation = load_native_activation(tx, predecessor_id)
        .await?
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    let serving = load_serving_lease(tx, predecessor_id, activation.receipt.lease_key)
        .await?
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    // Uses the same exact continuity and direct predecessor rules as the
    // incumbent's renewable serving path, not the first-install claim fields.
    let journal = read_recovery_journal(tx).await?;
    // Sample the lease after the journal I/O, so a slow observation cannot
    // turn an expired lease into a usable dispatch window.
    let now = if require_live_lease {
        current_serving_time(tx, heads, &serving).await?
    } else {
        // The deadline bounded the start of the stop, not local graceful
        // shutdown time. Confirm the same historical identity and heads.
        super::native_activation::validate_stopped_recovery_continuity(
            tx,
            heads,
            &serving,
            &activation,
        )
        .await?;
        rollout_lease_database_now(tx).await?
    };
    let bridge = &serving.lease.bridge;
    let plan_digest = digest_json(&(
        (
            "rustok.static_distribution.native_recovery_drain.v2",
            journal,
        ),
        heads.state.revision,
        heads.release_state.revision,
        heads.security_epoch,
        rollout_work_identity(&candidate),
        rollout_work_identity(&predecessor),
        &candidate.topology_digest,
        &predecessor.topology_digest,
        node_id,
        next.observation_revision,
        &next.candidate_artifact_digest,
        old.observation_revision,
        bridge,
        serving.lease.lease_key,
        serving.executor_id,
    ))
    .map_err(promotion_error)?;
    Ok((
        ModuleStaticNativeDrainPlan {
            rollout_state_revision: heads.state.revision,
            plan_digest,
            predecessor_pid: Some(bridge.boot.process_id),
            candidate,
            predecessor,
        },
        serving,
        now,
    ))
}

pub(super) async fn read_recovery_journal(
    tx: &DatabaseTransaction,
) -> Result<Vec<(String, i64)>, ModuleStaticDistributionRolloutError> {
    // The SQLite owner simulation exercises leases and fences without a
    // physical migration journal. Production does not accept that bypass.
    #[cfg(test)]
    if tx.get_database_backend() == sea_orm::DatabaseBackend::Sqlite {
        return Ok(Vec::new());
    }
    rustok_core::migrations::observe_postgres_migration_journal(tx)
        .await
        .map_err(|_| {
            ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "could not verify the live PostgreSQL migration journal for Recovery".into(),
            )
        })
}

fn validate_drain_authorization(
    command: &ModuleStaticNativeDrainAuthorizationCommand,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if command.rollout_id.is_nil()
        || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        || !valid_digest(&command.expected_plan_digest)
        || !valid_digest(&command.maintenance_evidence_digest)
        || command.context.tenant_id.is_some()
        || command.context.validate().is_err()
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

async fn record_drain_authorization(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeDrainAuthorizationCommand,
    plan: &ModuleStaticNativeDrainPlan,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    if plan.plan_digest != command.expected_plan_digest {
        return Err(ModuleStaticDistributionRolloutError::StaleRollout);
    }
    if native_predecessor_drain_recorded(tx, command.rollout_id).await? {
        return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
    }
    let now = rollout_lease_database_now(tx).await?;
    if command.expires_at <= now
        || command.expires_at - now > chrono::Duration::seconds(NATIVE_DRAIN_DECISION_SECONDS)
    {
        return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native maintenance decision is expired or unbounded".into(),
        ));
    }
    persist_authorization(tx, command).await?;
    let stored = load_authorization(tx, command.rollout_id)
        .await?
        .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?;
    let digest = crate::idempotency::semantic_request_digest(command).map_err(promotion_error)?;
    if stored.request_digest != digest
        || stored.idempotency_key != command.context.idempotency_key
        || stored.node_id != command.node_id
        || stored.plan_digest != command.expected_plan_digest
        || stored.trace_id != command.context.trace_id
        || stored.correlation_id != command.context.correlation_id
    {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    stored_native_deadline(
        command.expires_at,
        stored
            .decision_expires_at
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
    )
}

pub(super) fn native_drain_assignments<'a>(
    candidate: &'a ModuleStaticDistributionRollout,
    predecessor: &'a ModuleStaticDistributionRollout,
    node: &str,
) -> Result<
    (
        &'a ModuleStaticDistributionRolloutAssignment,
        &'a ModuleStaticDistributionRolloutAssignment,
    ),
    ModuleStaticDistributionRolloutError,
> {
    let ([next], [old]) = (
        candidate.assignments.as_slice(),
        predecessor.assignments.as_slice(),
    ) else {
        return Err(ModuleStaticDistributionRolloutError::InvalidTopology);
    };
    if next.role != ModuleStaticDistributionRole::Monolith
        || old.role != next.role
        || next.node_id != node
        || old.node_id != node
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidTopology);
    }
    Ok((next, old))
}

async fn claim_native_drain_with_heads(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    command: &ModuleStaticNativeDrainClaimCommand,
) -> Result<Option<ModuleStaticNativeDrainWorkItem>, ModuleStaticDistributionRolloutError> {
    let Some(rollout_id) = heads.state.desired_id.filter(|id| {
        *id != command.predecessor_rollout_id
            && heads.state.observed_id == Some(command.predecessor_rollout_id)
    }) else {
        return Ok(None);
    };
    let Some(grant) = load_authorization(tx, rollout_id).await? else {
        return Ok(None);
    };
    if grant.node_id != command.node_id || native_predecessor_drain_recorded(tx, rollout_id).await?
    {
        return Ok(None);
    }
    let plan = match load_native_drain_plan(tx, heads, rollout_id, &command.node_id, true).await {
        Ok(plan) if plan.plan_digest == grant.plan_digest => plan,
        Ok(_)
        | Err(
            ModuleStaticDistributionRolloutError::StaleRollout
            | ModuleStaticDistributionRolloutError::InvalidTransition
            | ModuleStaticDistributionRolloutError::InvalidTopology
            | ModuleStaticDistributionRolloutError::ClaimConflict,
        ) => return Ok(None),
        Err(error) => return Err(error),
    };
    let now = rollout_lease_database_now(tx).await?;
    let (_, old) = native_drain_assignments(&plan.candidate, &plan.predecessor, &command.node_id)?;
    let Some(active_expiry) = old.claim_expires_at else {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    };
    if active_expiry <= now {
        return Ok(None);
    }
    let Some(expiry) = dispatch_window(tx, rollout_id, command, &grant, now, active_expiry).await?
    else {
        return Ok(None);
    };
    Ok(Some(drain_work(
        plan,
        command.dispatch_key,
        grant,
        now,
        expiry,
    )))
}

async fn claim_native_recovery_drain_with_heads(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    command: &ModuleStaticNativeDrainClaimCommand,
) -> Result<Option<ModuleStaticNativeRecoveryDrainWorkItem>, ModuleStaticDistributionRolloutError> {
    let Some(rollout_id) = heads.state.desired_id.filter(|id| {
        *id != command.predecessor_rollout_id
            && heads.state.observed_id == Some(command.predecessor_rollout_id)
    }) else {
        return Ok(None);
    };
    let Some(grant) = load_authorization(tx, rollout_id).await? else {
        return Ok(None);
    };
    if grant.node_id != command.node_id || native_predecessor_drain_recorded(tx, rollout_id).await?
    {
        return Ok(None);
    }
    let (plan, serving, now) =
        match load_native_recovery_drain_context(tx, heads, rollout_id, &command.node_id, true)
            .await
        {
            Ok(context) => context,
            Err(
                ModuleStaticDistributionRolloutError::StaleRollout
                | ModuleStaticDistributionRolloutError::InvalidTransition
                | ModuleStaticDistributionRolloutError::InvalidTopology
                | ModuleStaticDistributionRolloutError::ClaimConflict
                | ModuleStaticDistributionRolloutError::AuthorizationDenied(_),
            ) => return Ok(None),
            Err(error) => return Err(error),
        };
    if plan.plan_digest != grant.plan_digest || serving.executor_id != command.actor_id {
        return Ok(None);
    }
    let Some(expiry) = dispatch_window(
        tx,
        rollout_id,
        command,
        &grant,
        now,
        serving.lease.expires_at,
    )
    .await?
    else {
        return Ok(None);
    };
    Ok(Some(ModuleStaticNativeRecoveryDrainWorkItem {
        predecessor_pid: serving.lease.bridge.boot.process_id,
        work: drain_work(plan, command.dispatch_key, grant, now, expiry),
    }))
}

async fn dispatch_window(
    tx: &DatabaseTransaction,
    rollout_id: Uuid,
    command: &ModuleStaticNativeDrainClaimCommand,
    grant: &DrainAuthorization,
    now: DateTime<Utc>,
    active_expiry: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, ModuleStaticDistributionRolloutError> {
    let Some(decision_deadline) = grant.decision_expires_at.filter(|deadline| *deadline > now)
    else {
        return Ok(None);
    };
    let expiry = match &grant.dispatch {
        Some(dispatch)
            if dispatch.key == command.dispatch_key
                && dispatch.actor_id == command.actor_id
                && dispatch.expires_at > now
                && dispatch.expires_at <= active_expiry
                && dispatch.expires_at <= decision_deadline =>
        {
            dispatch.expires_at
        }
        Some(_) => return Ok(None),
        None => {
            let expiry = now
                .checked_add_signed(chrono::Duration::seconds(NATIVE_DRAIN_DISPATCH_SECONDS))
                .ok_or(ModuleStaticDistributionRolloutError::LeaseOverflow)?
                .min(active_expiry)
                .min(decision_deadline);
            persist_dispatch(tx, rollout_id, command, expiry).await?;
            let persisted = load_authorization(tx, rollout_id)
                .await?
                .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
            let dispatch = persisted
                .dispatch
                .filter(|dispatch| {
                    dispatch.key == command.dispatch_key
                        && dispatch.actor_id == command.actor_id
                        && dispatch.expires_at == expiry
                })
                .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
            if persisted.decision_expires_at != Some(decision_deadline) {
                return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
            }
            dispatch.expires_at
        }
    };
    Ok(Some(expiry))
}

/// Storage may truncate sub-millisecond precision. Never accept a stored
/// deadline later than the signed one, or an unrelated shortened receipt.
pub(super) fn stored_native_deadline(
    signed: DateTime<Utc>,
    stored: DateTime<Utc>,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    if stored > signed || signed - stored >= chrono::Duration::milliseconds(1) {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(stored)
}

/// Authorization can expire while evidence or a receipt waits on storage.
/// Never commit a new grant after the independently authorized deadline.
pub(super) async fn ensure_native_authorization_live(
    tx: &DatabaseTransaction,
    expires_at: DateTime<Utc>,
    max_seconds: i64,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let now = rollout_lease_database_now(tx).await?;
    if now >= expires_at || expires_at - now > chrono::Duration::seconds(max_seconds) {
        return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native authorization expired or exceeded its bounded window before commit".into(),
        ));
    }
    Ok(now)
}

async fn recheck_drain_dispatch(
    tx: &DatabaseTransaction,
    work: &mut ModuleStaticNativeDrainWorkItem,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let checked = rollout_lease_database_now(tx).await?;
    // A backwards database clock must not lengthen an issued window.
    work.issued_at = work.issued_at.max(checked);
    if work.remaining_window().is_none() {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    Ok(())
}

fn dispatched_drain_context_matches(
    grant: &DrainAuthorization,
    command: &ModuleStaticNativePredecessorDrainCommand,
) -> bool {
    grant.node_id == command.node_id
        && grant.trace_id == command.context.trace_id
        && grant.correlation_id == command.context.correlation_id
        && grant.dispatch.as_ref().is_some_and(|dispatch| {
            dispatch.key == command.context.idempotency_key
                && dispatch.actor_id == command.context.actor_id
        })
}

fn drain_work(
    mut plan: ModuleStaticNativeDrainPlan,
    dispatch_key: Uuid,
    grant: DrainAuthorization,
    now: DateTime<Utc>,
    expiry: DateTime<Utc>,
) -> ModuleStaticNativeDrainWorkItem {
    for assignment in plan
        .candidate
        .assignments
        .iter_mut()
        .chain(plan.predecessor.assignments.iter_mut())
    {
        assignment.active_claim_id = None;
        assignment.claimed_by_agent = None;
        assignment.claim_expires_at = None;
        assignment.health_evidence = None; // May embed the active claim in its reference.
        assignment.reported_by = None;
        assignment.last_report_digest = None;
    }
    ModuleStaticNativeDrainWorkItem {
        dispatch_key,
        rollout_state_revision: plan.rollout_state_revision,
        candidate: plan.candidate,
        predecessor: plan.predecessor,
        issued_at: now,
        expires_at: expiry,
        trace_id: grant.trace_id,
        correlation_id: grant.correlation_id,
    }
}

async fn persist_dispatch(
    tx: &DatabaseTransaction,
    rollout_id: Uuid,
    command: &ModuleStaticNativeDrainClaimCommand,
    expiry: DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let rows = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_native_drain_authorizations
            SET dispatch_key = {}, dispatch_actor_id = {}, dispatch_expires_at = {}
            WHERE rollout_id = {} AND dispatch_key IS NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4)
            ),
            vec![
                backend.uuid_value(command.dispatch_key),
                backend.uuid_value(command.actor_id),
                backend.datetime_value(expiry),
                backend.uuid_value(rollout_id),
            ],
        ))
        .await
        .map_err(store_error)?
        .rows_affected();
    if rows == 1 {
        Ok(())
    } else {
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }
}

struct NativeDrainDispatch {
    key: Uuid,
    actor_id: Uuid,
    expires_at: DateTime<Utc>,
}

struct DrainAuthorization {
    idempotency_key: Uuid,
    plan_digest: String,
    request_digest: String,
    node_id: String,
    trace_id: String,
    correlation_id: Uuid,
    decision_expires_at: Option<DateTime<Utc>>,
    dispatch: Option<NativeDrainDispatch>,
}

pub(super) async fn is_recovery_stop_executor(
    tx: &DatabaseTransaction,
    rollout_id: Uuid,
    dispatch_key: Uuid,
    actor_id: Uuid,
) -> Result<bool, ModuleStaticDistributionRolloutError> {
    Ok(load_authorization(tx, rollout_id)
        .await?
        .and_then(|grant| grant.dispatch)
        .is_some_and(|dispatch| dispatch.key == dispatch_key && dispatch.actor_id == actor_id))
}

async fn load_authorization(
    tx: &DatabaseTransaction,
    rollout_id: Uuid,
) -> Result<Option<DrainAuthorization>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT idempotency_key, plan_digest, request_digest, node_id, trace_id, correlation_id,
            decision_expires_at, dispatch_key, dispatch_actor_id, dispatch_expires_at FROM module_static_native_drain_authorizations WHERE rollout_id = {}", backend.placeholder(1)),
        vec![backend.uuid_value(rollout_id)],
    )).await.map_err(store_error)?.map(|row| {
        Ok(DrainAuthorization {
            idempotency_key: uuid_from_row(&row, "idempotency_key", backend).map_err(store_error)?,
            plan_digest: row.try_get("", "plan_digest").map_err(store_error)?,
            request_digest: row.try_get("", "request_digest").map_err(store_error)?,
            node_id: row.try_get("", "node_id").map_err(store_error)?,
            trace_id: row.try_get("", "trace_id").map_err(store_error)?,
            correlation_id: uuid_from_row(&row, "correlation_id", backend).map_err(store_error)?,
            decision_expires_at: backend.optional_datetime_from_row(&row, "decision_expires_at").map_err(store_error)?,
            dispatch: match optional_uuid_from_row(&row, "dispatch_key", backend)? {
                None => None,
                Some(key) => Some(NativeDrainDispatch {
                    key,
                    actor_id: uuid_from_row(&row, "dispatch_actor_id", backend).map_err(store_error)?,
                    expires_at: backend.datetime_from_row(&row, "dispatch_expires_at").map_err(store_error)?,
                }),
            },
        })
    }).transpose()
}

async fn persist_authorization(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeDrainAuthorizationCommand,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let digest = crate::idempotency::semantic_request_digest(command).map_err(promotion_error)?;
    if let Some(existing) = load_authorization(tx, command.rollout_id).await? {
        return if existing.idempotency_key == command.context.idempotency_key
            && existing.request_digest == digest
            && existing.node_id == command.node_id
            && existing.trace_id == command.context.trace_id
            && existing.correlation_id == command.context.correlation_id
        {
            Ok(())
        } else {
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        };
    }
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let values = (1..=10)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let inserted = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_native_drain_authorizations (
            rollout_id, node_id, plan_digest, maintenance_evidence_digest, request_digest,
            idempotency_key, actor_id, trace_id, correlation_id, decision_expires_at, role
            ) VALUES ({values}, 'monolith') ON CONFLICT DO NOTHING"
            ),
            vec![
                backend.uuid_value(command.rollout_id),
                command.node_id.clone().into(),
                command.expected_plan_digest.clone().into(),
                command.maintenance_evidence_digest.clone().into(),
                digest.into(),
                backend.uuid_value(command.context.idempotency_key),
                backend.uuid_value(command.context.actor_id),
                command.context.trace_id.clone().into(),
                backend.uuid_value(command.context.correlation_id),
                backend.datetime_value(crate::backend::align_to_storage_precision(
                    command.expires_at,
                )),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() == 1 {
        Ok(())
    } else {
        Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
    }
}

/// Returns the actual matching clean-exit record, not a caller assertion.
pub(super) async fn load_launch_predecessor_receipt(
    tx: &DatabaseTransaction,
    plan: &ModuleStaticNativeDrainPlan,
    node_id: &str,
) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError> {
    let dispatch = load_authorization(tx, plan.candidate.rollout_id)
        .await?
        .filter(|authorization| authorization.plan_digest == plan.plan_digest)
        .and_then(|authorization| authorization.dispatch)
        .ok_or(ModuleStaticDistributionRolloutError::StaleRollout)?;
    let (next, old) = native_drain_assignments(&plan.candidate, &plan.predecessor, node_id)?;
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT request_digest, predecessor_pid FROM module_static_native_predecessor_drains
            WHERE rollout_id = {} AND predecessor_rollout_id = {} AND node_id = {} AND role = 'monolith'
                AND candidate_observation_revision = {} AND predecessor_observation_revision = {}
                AND candidate_artifact_digest = {} AND predecessor_artifact_digest = {}
                AND idempotency_key = {} AND actor_id = {}",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
            backend.placeholder(4), backend.placeholder(5), backend.placeholder(6),
            backend.placeholder(7), backend.placeholder(8), backend.placeholder(9)),
        vec![
            backend.uuid_value(plan.candidate.rollout_id),
            backend.uuid_value(plan.predecessor.rollout_id),
            node_id.to_owned().into(),
            revision_value(next.observation_revision)?,
            revision_value(old.observation_revision)?,
            next.candidate_artifact_digest.clone().into(),
            old.candidate_artifact_digest.clone().into(),
            backend.uuid_value(dispatch.key),
            backend.uuid_value(dispatch.actor_id),
        ],
    )).await.map_err(store_error)?.ok_or(ModuleStaticDistributionRolloutError::InvalidTransition)?;
    let evidence_digest: String = row.try_get("", "request_digest").map_err(store_error)?;
    let predecessor_pid: i64 = row.try_get("", "predecessor_pid").map_err(store_error)?;
    if !valid_digest(&evidence_digest)
        || plan
            .predecessor_pid
            .is_some_and(|pid| i64::from(pid) != predecessor_pid)
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    Ok(ModuleStaticNativePredecessorDrainReceipt {
        rollout_id: plan.candidate.rollout_id,
        predecessor_rollout_id: plan.predecessor.rollout_id,
        node_id: node_id.to_owned(),
        idempotency_key: dispatch.key,
        evidence_digest,
    })
}

fn validate_command(
    command: &ModuleStaticNativePredecessorDrainCommand,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if command.rollout_id.is_nil()
        || command.predecessor_rollout_id.is_nil()
        || command.rollout_id == command.predecessor_rollout_id
        || command.expected_rollout_state_revision == 0
        || command.predecessor_observation_revision == 0
        || command.candidate_observation_revision == 0
        || command.predecessor_pid == 0
        || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        || !valid_digest(&command.candidate_artifact_digest)
        || !valid_digest(&command.predecessor_artifact_digest)
        || command.context.tenant_id.is_some()
        || command.context.validate().is_err()
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn validate_assignments(
    command: &ModuleStaticNativePredecessorDrainCommand,
    candidate: &ModuleStaticDistributionRolloutAssignment,
    old: &ModuleStaticDistributionRolloutAssignment,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if candidate.phase != ModuleReconciliationPhase::Prepared
        || old.phase != ModuleReconciliationPhase::Active
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
    }
    if candidate.observation_revision != command.candidate_observation_revision
        || old.observation_revision != command.predecessor_observation_revision
        || candidate.candidate_artifact_digest != command.candidate_artifact_digest
        || old.candidate_artifact_digest != command.predecessor_artifact_digest
        || candidate.predecessor_artifact_digest.as_deref()
            != Some(command.predecessor_artifact_digest.as_str())
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    Ok(())
}

fn receipt(
    command: ModuleStaticNativePredecessorDrainCommand,
    digest: String,
) -> ModuleStaticNativePredecessorDrainReceipt {
    ModuleStaticNativePredecessorDrainReceipt {
        rollout_id: command.rollout_id,
        predecessor_rollout_id: command.predecessor_rollout_id,
        node_id: command.node_id,
        idempotency_key: command.context.idempotency_key,
        evidence_digest: digest,
    }
}

pub(super) async fn native_predecessor_drain_recorded(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
) -> Result<bool, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_static_native_predecessor_drains WHERE rollout_id = {} LIMIT 1",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(rollout_id)],
        ))
        .await
        .map_err(store_error)?;
    Ok(row.is_some())
}

async fn already_recorded<C: ConnectionTrait>(
    db: &C,
    command: &ModuleStaticNativePredecessorDrainCommand,
    digest: &str,
) -> Result<bool, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(store_error)?;
    let existing = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
            "SELECT idempotency_key, request_digest FROM module_static_native_predecessor_drains
             WHERE rollout_id = {} AND node_id = {} AND role = 'monolith'",
            backend.placeholder(1), backend.placeholder(2),
        ),
            vec![
                backend.uuid_value(command.rollout_id),
                command.node_id.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(row) = existing else {
        return Ok(false);
    };
    let key = uuid_from_row(&row, "idempotency_key", backend).map_err(store_error)?;
    let recorded: String = row.try_get("", "request_digest").map_err(store_error)?;
    if key != command.context.idempotency_key || recorded != digest {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(true)
}

async fn persist(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativePredecessorDrainCommand,
    digest: &str,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let values = (1..=11)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let written = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_native_predecessor_drains (
             rollout_id, predecessor_rollout_id, node_id, predecessor_pid,
             candidate_observation_revision, predecessor_observation_revision,
             candidate_artifact_digest, predecessor_artifact_digest,
             actor_id, idempotency_key, request_digest, role)
             VALUES ({values}, 'monolith') ON CONFLICT DO NOTHING"
            ),
            vec![
                backend.uuid_value(command.rollout_id),
                backend.uuid_value(command.predecessor_rollout_id),
                command.node_id.clone().into(),
                i64::from(command.predecessor_pid).into(),
                i64::try_from(command.candidate_observation_revision)
                    .map_err(|_| ModuleStaticDistributionRolloutError::RevisionOverflow)?
                    .into(),
                i64::try_from(command.predecessor_observation_revision)
                    .map_err(|_| ModuleStaticDistributionRolloutError::RevisionOverflow)?
                    .into(),
                command.candidate_artifact_digest.clone().into(),
                command.predecessor_artifact_digest.clone().into(),
                backend.uuid_value(command.context.actor_id),
                backend.uuid_value(command.context.idempotency_key),
                digest.to_owned().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if written.rows_affected() != 1 && !already_recorded(tx, command, digest).await? {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    fn command() -> ModuleStaticNativePredecessorDrainCommand {
        ModuleStaticNativePredecessorDrainCommand {
            rollout_id: Uuid::new_v4(),
            predecessor_rollout_id: Uuid::new_v4(),
            node_id: Uuid::new_v4().to_string(),
            expected_rollout_state_revision: 5,
            candidate_observation_revision: 1,
            predecessor_observation_revision: 3,
            candidate_artifact_digest: format!("sha256:{}", "a".repeat(64)),
            predecessor_artifact_digest: format!("sha256:{}", "b".repeat(64)),
            predecessor_pid: 42,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "native-drain-test".to_owned(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        }
    }

    #[tokio::test]
    async fn drain_dispatch_replay_requires_live_bounded_decision_and_exact_context() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        let now = rollout_lease_database_now(&tx).await.unwrap();
        let command = command();
        let claim = ModuleStaticNativeDrainClaimCommand {
            predecessor_rollout_id: command.predecessor_rollout_id,
            dispatch_key: command.context.idempotency_key,
            actor_id: command.context.actor_id,
            node_id: command.node_id.clone(),
        };
        let expiry = now + chrono::Duration::seconds(5);
        let mut grant = DrainAuthorization {
            idempotency_key: Uuid::new_v4(),
            plan_digest: command.candidate_artifact_digest.clone(),
            request_digest: command.predecessor_artifact_digest.clone(),
            node_id: command.node_id.clone(),
            trace_id: command.context.trace_id.clone(),
            correlation_id: command.context.correlation_id,
            decision_expires_at: None,
            dispatch: Some(NativeDrainDispatch {
                key: claim.dispatch_key,
                actor_id: claim.actor_id,
                expires_at: expiry,
            }),
        };
        // A historical dispatch without a deadline may be recorded as an
        // exit, but cannot reissue execution authority.
        assert!(
            dispatch_window(&tx, command.rollout_id, &claim, &grant, now, expiry)
                .await
                .unwrap()
                .is_none()
        );
        grant.decision_expires_at = Some(now + chrono::Duration::seconds(4));
        assert!(
            dispatch_window(&tx, command.rollout_id, &claim, &grant, now, expiry)
                .await
                .unwrap()
                .is_none()
        );
        grant.decision_expires_at = Some(expiry);
        assert_eq!(
            dispatch_window(&tx, command.rollout_id, &claim, &grant, now, expiry)
                .await
                .unwrap(),
            Some(expiry)
        );
        assert!(dispatched_drain_context_matches(&grant, &command));
        assert_eq!(stored_native_deadline(expiry, expiry).unwrap(), expiry);
        assert!(
            stored_native_deadline(expiry, expiry + chrono::Duration::milliseconds(1)).is_err()
        );
        assert!(
            stored_native_deadline(expiry, expiry - chrono::Duration::milliseconds(1)).is_err()
        );

        let mut conflicting = command.clone();
        conflicting.context.correlation_id = Uuid::new_v4();
        assert!(!dispatched_drain_context_matches(&grant, &conflicting));
        assert!(
            ensure_native_authorization_live(&tx, now, 300)
                .await
                .is_err()
        );
        assert!(
            ensure_native_authorization_live(&tx, now + chrono::Duration::seconds(600), 300)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn sqlite_drain_journal_replays_exact_evidence_and_rejects_replacement() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_static_distribution_rollout_assignments (
             rollout_id TEXT NOT NULL, node_id TEXT NOT NULL, role TEXT NOT NULL,
             PRIMARY KEY (rollout_id,node_id,role))",
        )
        .await
        .unwrap();
        crate::migrations::m20261213_000324_native_predecessor_drains::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let command = command();
        validate_command(&command).unwrap();
        for id in [command.rollout_id, command.predecessor_rollout_id] {
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO module_static_distribution_rollout_assignments VALUES (?1, ?2, 'monolith')",
                vec![id.to_string().into(), command.node_id.clone().into()],
            )).await.unwrap();
        }

        let digest = crate::idempotency::semantic_request_digest(&command).unwrap();
        let tx = db.begin().await.unwrap();
        assert!(!already_recorded(&tx, &command, &digest).await.unwrap());
        assert!(
            !native_predecessor_drain_recorded(&tx, command.rollout_id)
                .await
                .unwrap()
        );
        persist(&tx, &command, &digest).await.unwrap();
        tx.commit().await.unwrap();
        let tx = db.begin().await.unwrap();
        assert!(already_recorded(&tx, &command, &digest).await.unwrap());
        assert!(
            native_predecessor_drain_recorded(&tx, command.rollout_id)
                .await
                .unwrap()
        );
        assert!(
            !native_predecessor_drain_recorded(&tx, command.predecessor_rollout_id)
                .await
                .unwrap()
        );
        persist(&tx, &command, &digest).await.unwrap();

        let mut changed = command.clone();
        changed.predecessor_pid += 1;
        let changed_digest = crate::idempotency::semantic_request_digest(&changed).unwrap();
        assert!(matches!(
            persist(&tx, &changed, &changed_digest).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        tx.commit().await.unwrap();
        let row = db.query_one_raw(Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT COUNT(*) AS receipts, MIN(predecessor_pid) AS pid FROM module_static_native_predecessor_drains",
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "receipts").unwrap(), 1);
        assert_eq!(row.try_get::<i64>("", "pid").unwrap(), 42);
    }

    #[test]
    fn drain_command_requires_the_exact_distinct_predecessor() {
        let mut command = command();
        validate_command(&command).unwrap();
        command.predecessor_rollout_id = command.rollout_id;
        assert!(matches!(
            validate_command(&command),
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));
    }
}
