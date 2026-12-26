//! Control-plane lease for sustained candidate ingress. It does not open
//! routes or advance rollout state. An expired lease can never be revived.
use super::native_activation::{load_native_activation, validate_serving_continuity};
use super::native_drain::{
    NativeDrainHeads, lock_native_drain_heads, native_drain_transaction, stored_native_deadline,
};
use super::native_ingress::{
    ingress_observation_digest, load_ingress_dispatch, load_recovery_ingress_dispatch,
};
use super::native_launch::{load_confirmed_native_boot, load_confirmed_native_recovery_boot};
use super::*;

const LEASE_SECONDS: i64 = 5;
const MAX_AUTHORIZATION_SECONDS: i64 = 300;
const MAX_OBSERVATION_SECONDS: i64 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ServingPurpose {
    Update,
    Recovery,
}

impl ServingPurpose {
    pub(super) fn transition_kind(self) -> ModuleStaticDistributionTransitionKind {
        match self {
            Self::Update => ModuleStaticDistributionTransitionKind::Update,
            Self::Recovery => ModuleStaticDistributionTransitionKind::Recovery,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeServingAuthorizationCommand {
    pub ingress: ModuleStaticNativeIngressObservationReceipt,
    pub executor_id: Uuid,
    pub node_id: String,
    pub evidence_digest: String,
    pub authorized_until: DateTime<Utc>,
    pub context: ModuleCommandContext,
}

impl ModuleStaticNativeServingAuthorizationCommand {
    pub const MAX_AUTHORIZATION_SECONDS: i64 = MAX_AUTHORIZATION_SECONDS;
}

/// Credential-free live facts for the independent serving signer. This
/// inspection neither writes a lease nor extends temporary ingress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModuleStaticNativeServingPlan {
    pub receipt: ModuleStaticNativeIngressObservationReceipt,
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub executor_id: Uuid,
    pub ingress_port: u16,
    pub backend_port: u16,
}

/// Delivery hint for the existing executor. A live generation-one owner
/// lease and exact same-child handoff are still required before renewal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeServingHandoff {
    pub receipt: ModuleStaticNativeIngressObservationReceipt,
    pub lease_key: Uuid,
    pub initial_expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeServingReadCommand {
    pub rollout_id: Uuid,
    pub lease_key: Uuid,
    pub node_id: String,
    pub executor_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeServingRenewCommand {
    pub lease_key: Uuid,
    pub expected_generation: u64,
    pub observation: ModuleStaticNativeIngressObservation,
    /// From the execution transport, never wire JSON.
    pub node_id: String,
    pub executor_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeServingLease {
    pub lease_key: Uuid,
    pub generation: u64,
    pub bridge: ModuleStaticNativeIngressWorkItem,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl ModuleStaticNativeServingLease {
    pub fn remaining_window(&self) -> Option<std::time::Duration> {
        let budget = (self.expires_at - self.issued_at).to_std().ok()?;
        (!budget.is_zero() && budget <= std::time::Duration::from_secs(LEASE_SECONDS as u64))
            .then_some(budget)
    }
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    pub async fn inspect_native_serving_plan(
        &self,
        receipt: &ModuleStaticNativeIngressObservationReceipt,
        node_id: &str,
    ) -> Result<ModuleStaticNativeServingPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let (bridge, executor_id, _, _) = load_serving_ingress(&tx, receipt, node_id).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleStaticNativeServingPlan {
            receipt: receipt.clone(),
            boot: bridge.boot,
            executor_id,
            ingress_port: bridge.ingress_port,
            backend_port: bridge.backend_port,
        })
    }

    /// The operator can issue a single independently approved lease only
    /// while the exact original ingress observation and admission are live.
    /// Retrying the same decision cannot extend the window.
    pub async fn authorize_native_serving(
        &self,
        command: ModuleStaticNativeServingAuthorizationCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.authorize_serving_for(command, None).await
    }

    /// Reserve the same owner-managed lease for an independently reviewed
    /// Recovery bridge. This is not activation or an agent delivery token.
    /// The Update path cannot read, renew, or acknowledge this lease.
    pub async fn authorize_native_recovery_serving(
        &self,
        command: ModuleStaticNativeServingAuthorizationCommand,
        expected_cutover_plan_digest: &str,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.authorize_serving_for(command, Some(expected_cutover_plan_digest))
            .await
    }

    async fn authorize_serving_for(
        &self,
        command: ModuleStaticNativeServingAuthorizationCommand,
        recovery_plan: Option<&str>,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        let ingress = &command.ingress;
        let key = command.context.idempotency_key;
        let purpose = if recovery_plan.is_some() {
            ServingPurpose::Recovery
        } else {
            ServingPurpose::Update
        };
        if command.executor_id.is_nil()
            || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
            || !valid_digest(&command.evidence_digest)
            || !valid_digest(&ingress.evidence_digest)
            || command.evidence_digest == ingress.evidence_digest
            || [ingress.publication_key, ingress.dispatch_key].contains(&key)
            || command.context.tenant_id.is_some()
            || command.context.validate().is_err()
            || recovery_plan.is_some_and(|digest| !valid_digest(digest))
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        self.authorize_serving_intent(&tx, &command, recovery_plan)
            .await?;
        let (bridge, executor_id, observed, now) = load_observed_native_ingress(
            &tx,
            ingress,
            &command.node_id,
            purpose == ServingPurpose::Recovery,
        )
        .await?;
        check_recovery_plan(recovery_plan, ingress, &bridge, executor_id, observed, now)?;
        if command.executor_id != executor_id
            || [
                bridge.traffic_decision_key,
                bridge.worker_admission_key,
                bridge.boot.dispatch_key,
            ]
            .contains(&key)
            || command.authorized_until <= now
            || command.authorized_until - now > chrono::Duration::seconds(MAX_AUTHORIZATION_SECONDS)
        {
            return Err(serving_denied());
        }
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let (launch, _, _) = match purpose {
            ServingPurpose::Update => load_confirmed_native_boot(&tx, &bridge.boot).await?,
            ServingPurpose::Recovery => {
                load_confirmed_native_recovery_boot(&tx, &bridge.boot).await?
            }
        };
        let semantic_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        // Preserve the previously persisted Update request identity. Recovery
        // additionally binds the separate cutover plan to its own domain.
        let digest = match recovery_plan {
            None => semantic_digest,
            Some(plan) => digest_json(&(
                "rustok.static_distribution.native_recovery_serving",
                plan,
                semantic_digest,
            ))
            .map_err(promotion_error)?,
        };
        let expiry = next_expiry(now, command.authorized_until)?;
        let values = (1..=15)
            .map(|n| backend.placeholder(n))
            .collect::<Vec<_>>()
            .join(", ");
        let insert = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO module_static_native_serving_leases (
                rollout_id, lease_key, operator_id, trace_id, correlation_id, executor_id,
                request_digest, evidence_digest, launch_plan_digest, bridge_json, last_observation_digest, observed_at,
                issued_at, expires_at, authorized_until, generation
            ) VALUES ({values}, 1) ON CONFLICT DO NOTHING"),
            vec![backend.uuid_value(ingress.rollout_id), backend.uuid_value(key), backend.uuid_value(command.context.actor_id),
                command.context.trace_id.clone().into(), backend.uuid_value(command.context.correlation_id),
                backend.uuid_value(command.executor_id), digest.clone().into(), command.evidence_digest.clone().into(),
                launch.launch_plan_digest.clone().into(), serde_json::to_string(&bridge).map_err(json_error)?.into(),
                ingress.evidence_digest.clone().into(),
                backend.datetime_value(observed), backend.datetime_value(now), backend.datetime_value(expiry),
                backend.datetime_value(command.authorized_until)],
        )).await.map_err(store_error)?;
        if insert.rows_affected() > 1 {
            return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
        }
        let state = load_serving_lease(&tx, ingress.rollout_id, key)
            .await?
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?;
        if state.request_digest != digest
            || state.lease.generation != 1
            || state.operator_id != command.context.actor_id
            || state.trace_id != command.context.trace_id
            || state.correlation_id != command.context.correlation_id
            || state.executor_id != executor_id
            || state.evidence_digest != command.evidence_digest
            || state.launch_plan_digest != launch.launch_plan_digest
            || state.last_observation_digest != ingress.evidence_digest
            || state.observed_at != observed
            || !same_bridge(&state.lease.bridge, &bridge)
            || (insert.rows_affected() == 1
                && (state.lease.issued_at != now || state.activation_continuity))
        {
            return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
        }
        stored_native_deadline(command.authorized_until, state.authorized_until)?;
        if state.lease.expires_at != next_expiry(state.lease.issued_at, state.authorized_until)? {
            return Err(serving_denied());
        }
        self.authorize_serving_intent(&tx, &command, recovery_plan)
            .await?;
        let (current_bridge, current_executor, current_observed, current_now) =
            load_observed_native_ingress(
                &tx,
                ingress,
                &command.node_id,
                purpose == ServingPurpose::Recovery,
            )
            .await?;
        check_recovery_plan(
            recovery_plan,
            ingress,
            &current_bridge,
            current_executor,
            current_observed,
            current_now,
        )?;
        if !same_bridge(&current_bridge, &bridge)
            || current_executor != executor_id
            || current_observed != observed
        {
            return Err(serving_denied());
        }
        let heads = lock_native_drain_heads(&tx).await?;
        let checked_at = current_serving_time_for(&tx, &heads, &state, purpose).await?;
        check_recovery_plan(
            recovery_plan,
            ingress,
            &current_bridge,
            current_executor,
            current_observed,
            checked_at,
        )?;
        if checked_at >= ingress.valid_until || !fresh_observation(observed, checked_at) {
            return Err(serving_denied());
        }
        let lease = state.lease;
        tx.commit().await.map_err(store_error)?;
        Ok(lease)
    }

    async fn authorize_serving_intent(
        &self,
        tx: &DatabaseTransaction,
        command: &ModuleStaticNativeServingAuthorizationCommand,
        recovery_plan: Option<&str>,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        match recovery_plan {
            Some(plan) => {
                self.authorizer
                    .authorize_native_recovery_serving_intent(tx, command, plan)
                    .await
            }
            None => {
                self.authorizer
                    .authorize_native_serving_intent(tx, command)
                    .await
            }
        }
    }

    pub(super) async fn read_authenticated_native_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.read_serving_for(command, ServingPurpose::Update).await
    }

    pub(super) async fn read_authenticated_native_recovery_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.read_serving_for(command, ServingPurpose::Recovery)
            .await
    }

    async fn read_serving_for(
        &self,
        command: ModuleStaticNativeServingReadCommand,
        purpose: ServingPurpose,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let state = load_serving_lease(&tx, command.rollout_id, command.lease_key)
            .await?
            .ok_or_else(serving_denied)?;
        if state.executor_id != command.executor_id
            || state.lease.bridge.boot.node_id != command.node_id
        {
            return Err(serving_denied());
        }
        let now = current_serving_time_for(&tx, &heads, &state, purpose).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleStaticNativeServingLease {
            issued_at: now,
            ..state.lease
        })
    }

    /// Accept a newer measurement from the only permitted execution actor.
    /// The previous generation is a CAS fence, not a renewal token on replay.
    pub(super) async fn renew_authenticated_native_serving(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.renew_serving_for(command, ServingPurpose::Update)
            .await
    }

    pub(super) async fn renew_authenticated_native_recovery_serving(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.renew_serving_for(command, ServingPurpose::Recovery)
            .await
    }

    async fn renew_serving_for(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
        purpose: ServingPurpose,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        let observation = &command.observation;
        let tx = native_drain_transaction(&self.db).await?;
        let heads = lock_native_drain_heads(&tx).await?;
        let state = load_serving_lease(&tx, observation.rollout_id, command.lease_key)
            .await?
            .ok_or_else(serving_denied)?;
        let bridge = &state.lease.bridge;
        if state.executor_id != command.executor_id
            || bridge.boot.node_id != command.node_id
            || command.expected_generation != state.lease.generation
            || (purpose == ServingPurpose::Recovery && !state.activation_continuity)
            || observation.publication_key != bridge.publication_key
            || observation.dispatch_key != bridge.dispatch_key
            || observation.process_id != bridge.boot.process_id
            || observation.ingress_port != bridge.ingress_port
            || observation.backend_port != bridge.backend_port
            || !valid_digest(&observation.serving_body_digest)
            || !valid_digest(&observation.readiness_body_digest)
            || observation.serving_body_digest == observation.readiness_body_digest
            || (bridge.approved_readiness_status == ModuleStaticNativeReadinessStatus::Ok
                && observation.readiness_status != ModuleStaticNativeReadinessStatus::Ok)
            || observation.checked_at <= state.observed_at
            || observation.checked_at <= state.lease.issued_at
        {
            return Err(serving_denied());
        }
        let now = current_serving_time_for(&tx, &heads, &state, purpose).await?;
        if !fresh_observation(observation.checked_at, now) {
            return Err(serving_denied());
        }
        let expiry = next_expiry(now, state.authorized_until)?;
        if expiry <= state.lease.expires_at {
            return Err(serving_denied());
        }
        let generation = state
            .lease
            .generation
            .checked_add(1)
            .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let proof = digest_json(&(
            match purpose {
                ServingPurpose::Update => "rustok.static_distribution.native_serving.renew",
                ServingPurpose::Recovery => {
                    "rustok.static_distribution.native_recovery_serving.renew"
                }
            },
            command.lease_key,
            generation,
            observation,
        ))
        .map_err(promotion_error)?;
        let p = |n| backend.placeholder(n);
        let updated = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE module_static_native_serving_leases
                SET generation = {}, observed_at = {}, issued_at = {}, expires_at = {}, last_observation_digest = {}
                WHERE rollout_id = {} AND lease_key = {} AND generation = {}",
                p(1), p(2), p(3), p(4), p(5), p(6), p(7), p(8)),
            vec![revision_value(generation)?, backend.datetime_value(observation.checked_at),
                backend.datetime_value(now), backend.datetime_value(expiry), proof.clone().into(),
                backend.uuid_value(observation.rollout_id), backend.uuid_value(command.lease_key),
                revision_value(command.expected_generation)?],
        )).await.map_err(store_error)?;
        if updated.rows_affected() != 1 {
            return Err(serving_denied());
        }
        let persisted = load_serving_lease(&tx, observation.rollout_id, command.lease_key)
            .await?
            .ok_or_else(serving_denied)?;
        let mut expected = state.clone();
        expected.lease.generation = generation;
        expected.lease.issued_at = now;
        expected.lease.expires_at = expiry;
        expected.observed_at =
            stored_native_deadline(observation.checked_at, persisted.observed_at)?;
        expected.last_observation_digest = proof;
        if persisted != expected {
            return Err(serving_denied());
        }
        // The old generation must still be live when the write settles.
        // A slow update cannot renew an expired predecessor into a new lease.
        let current_heads = lock_native_drain_heads(&tx).await?;
        let previous_now = current_serving_time_for(&tx, &current_heads, &state, purpose).await?;
        let checked_at = current_serving_time_for(&tx, &current_heads, &persisted, purpose)
            .await?
            .max(previous_now);
        if checked_at >= state.lease.expires_at
            || !fresh_observation(observation.checked_at, checked_at)
        {
            return Err(serving_denied());
        }
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleStaticNativeServingLease {
            issued_at: checked_at,
            ..persisted.lease
        })
    }
}

/// A trusted host can verify only the exact boot and private backend port.
/// It cannot mint, renew, or resurrect a serving lease.
pub async fn verify_native_serving_lease(
    db: &DatabaseConnection,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    backend_port: u16,
    lease_key: Uuid,
) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
    verify_native_host_serving(
        db,
        boot,
        backend_port,
        lease_key,
        None,
        ServingPurpose::Update,
    )
    .await
}

/// Recovery has no legacy read-only handoff. The exact retained host must
/// acknowledge continuity before using its renewable lease.
pub async fn verify_native_recovery_serving_lease(
    db: &DatabaseConnection,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    backend_port: u16,
    lease_key: Uuid,
) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
    verify_native_host_serving(
        db,
        boot,
        backend_port,
        lease_key,
        None,
        ServingPurpose::Recovery,
    )
    .await
}

/// A continuity-aware successor acknowledges generation one before it tells
/// the agent to renew. Legacy processes use only the read-only verifier.
/// This records protocol support, not activation permission or readiness.
pub async fn confirm_native_serving_continuity(
    db: &DatabaseConnection,
    traffic: &ModuleStaticNativeTrafficCommand,
    lease_key: Uuid,
) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
    verify_native_host_serving(
        db,
        &traffic.boot,
        traffic.loopback_port,
        lease_key,
        Some(traffic),
        ServingPurpose::Update,
    )
    .await
}

/// Trusted Recovery host boundary, distinct from the Update control frame.
/// This proves the same child adopted its lease, not permanent activation.
pub async fn confirm_native_recovery_serving_continuity(
    db: &DatabaseConnection,
    traffic: &ModuleStaticNativeTrafficCommand,
    lease_key: Uuid,
) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
    verify_native_host_serving(
        db,
        &traffic.boot,
        traffic.loopback_port,
        lease_key,
        Some(traffic),
        ServingPurpose::Recovery,
    )
    .await
}

async fn verify_native_host_serving(
    db: &DatabaseConnection,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    backend_port: u16,
    lease_key: Uuid,
    continuity: Option<&ModuleStaticNativeTrafficCommand>,
    purpose: ServingPurpose,
) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
    let tx = native_drain_transaction(db).await?;
    let heads = lock_native_drain_heads(&tx).await?;
    let state = load_serving_lease(&tx, boot.rollout_id, lease_key)
        .await?
        .ok_or_else(serving_denied)?;
    if state.lease.bridge.boot != *boot || state.lease.bridge.backend_port != backend_port {
        return Err(serving_denied());
    }
    if purpose == ServingPurpose::Recovery && continuity.is_none() && !state.activation_continuity {
        return Err(serving_denied());
    }
    let mut now = current_serving_time_for(&tx, &heads, &state, purpose).await?;
    if let Some(traffic) = continuity {
        if state.lease.generation != 1
            || state.lease.bridge.worker_admission_key != traffic.worker_admission_key
            || state.lease.bridge.traffic_decision_key != traffic.decision_key
        {
            return Err(serving_denied());
        }
        // The host must present the exact consumed traffic authority, not
        // just a guessed decision key and matching PID.
        serving_parent_window(&tx, traffic, purpose).await?;
        if !state.activation_continuity {
            let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
            let updated = tx
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                    "UPDATE module_static_native_serving_leases SET activation_continuity = TRUE
                     WHERE rollout_id = {} AND lease_key = {} AND generation = 1",
                    backend.placeholder(1), backend.placeholder(2),
                ),
                    vec![
                        backend.uuid_value(boot.rollout_id),
                        backend.uuid_value(lease_key),
                    ],
                ))
                .await
                .map_err(store_error)?;
            if updated.rows_affected() != 1 {
                return Err(serving_denied());
            }
            let persisted = load_serving_lease(&tx, boot.rollout_id, lease_key)
                .await?
                .ok_or_else(serving_denied)?;
            let mut expected = state.clone();
            expected.activation_continuity = true;
            if persisted != expected {
                return Err(serving_denied());
            }
        }
        let current_heads = lock_native_drain_heads(&tx).await?;
        now = now.max(current_serving_time_for(&tx, &current_heads, &state, purpose).await?);
        // This is a one-time handoff from still-live temporary traffic.
        let window = serving_parent_window(&tx, traffic, purpose).await?;
        now = now.max(window.issued_at);
        if now >= state.lease.expires_at
            || (purpose == ServingPurpose::Recovery && now >= state.lease.bridge.expires_at)
        {
            return Err(serving_denied());
        }
    }
    tx.commit().await.map_err(store_error)?;
    Ok(ModuleStaticNativeServingLease {
        issued_at: now,
        ..state.lease
    })
}

async fn serving_parent_window(
    tx: &DatabaseTransaction,
    traffic: &ModuleStaticNativeTrafficCommand,
    purpose: ServingPurpose,
) -> Result<ModuleStaticNativeTrafficWindow, ModuleStaticDistributionRolloutError> {
    let (window, _) = match purpose {
        ServingPurpose::Update => {
            super::native_traffic::load_native_traffic_window(tx, traffic, false).await?
        }
        ServingPurpose::Recovery => {
            super::native_traffic::load_live_recovery_traffic_window(tx, traffic).await?
        }
    };
    Ok(window)
}

async fn load_serving_ingress(
    tx: &DatabaseTransaction,
    receipt: &ModuleStaticNativeIngressObservationReceipt,
    node_id: &str,
) -> Result<
    (
        ModuleStaticNativeIngressWorkItem,
        Uuid,
        DateTime<Utc>,
        DateTime<Utc>,
    ),
    ModuleStaticDistributionRolloutError,
> {
    load_observed_native_ingress(tx, receipt, node_id, false).await
}

fn check_recovery_plan(
    expected: Option<&str>,
    receipt: &ModuleStaticNativeIngressObservationReceipt,
    bridge: &ModuleStaticNativeIngressWorkItem,
    executor: Uuid,
    observed: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if let Some(expected) = expected {
        let plan = super::recovery_cutover::plan_from_observation(
            receipt, bridge, executor, observed, now,
        )?;
        if plan.plan_digest != expected {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
    }
    Ok(())
}

pub(super) async fn load_observed_native_ingress(
    tx: &DatabaseTransaction,
    receipt: &ModuleStaticNativeIngressObservationReceipt,
    node_id: &str,
    recovery: bool,
) -> Result<
    (
        ModuleStaticNativeIngressWorkItem,
        Uuid,
        DateTime<Utc>,
        DateTime<Utc>,
    ),
    ModuleStaticDistributionRolloutError,
> {
    if !valid_digest(&receipt.evidence_digest) {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT actor_id, recorded_at, observed_at, observation_json
                 FROM module_static_native_ingress_observations
                 WHERE rollout_id = {} AND dispatch_key = {} AND evidence_digest = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(receipt.rollout_id),
                backend.uuid_value(receipt.dispatch_key),
                receipt.evidence_digest.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(serving_denied)?;
    let executor = uuid_from_row(&row, "actor_id", backend).map_err(store_error)?;
    let claim = ModuleStaticNativeIngressClaimCommand {
        rollout_id: receipt.rollout_id,
        publication_key: receipt.publication_key,
        dispatch_key: receipt.dispatch_key,
        node_id: node_id.to_owned(),
        actor_id: executor,
    };
    let dispatch = if recovery {
        load_recovery_ingress_dispatch(tx, claim).await
    } else {
        load_ingress_dispatch(tx, claim, false).await
    };
    let (bridge, dispatched_at) = dispatch?.ok_or_else(serving_denied)?;
    let observed = backend
        .datetime_from_row(&row, "observed_at")
        .map_err(store_error)?;
    let observation: ModuleStaticNativeIngressObservation = serde_json::from_str(
        &row.try_get::<String>("", "observation_json")
            .map_err(store_error)?,
    )
    .map_err(json_error)?;
    let now = rollout_lease_database_now(tx).await?;
    if observation.rollout_id != receipt.rollout_id
        || observation.publication_key != receipt.publication_key
        || observation.dispatch_key != receipt.dispatch_key
        || observation.process_id != bridge.boot.process_id
        || observation.ingress_port != bridge.ingress_port
        || observation.backend_port != bridge.backend_port
        || !valid_digest(&observation.serving_body_digest)
        || !valid_digest(&observation.readiness_body_digest)
        || observation.serving_body_digest == observation.readiness_body_digest
        || (bridge.approved_readiness_status == ModuleStaticNativeReadinessStatus::Ok
            && observation.readiness_status != ModuleStaticNativeReadinessStatus::Ok)
        || observation.checked_at < dispatched_at
        || stored_native_deadline(observation.checked_at, observed).is_err()
        || ingress_observation_digest(&bridge, executor, &observation, recovery)?
            != receipt.evidence_digest
        || receipt.recorded_at < observed
        || receipt.recorded_at > now
        || receipt.recorded_at >= bridge.expires_at
        || receipt.valid_until != bridge.expires_at
        || backend
            .datetime_from_row(&row, "recorded_at")
            .map_err(store_error)?
            != receipt.recorded_at
        || !fresh_observation(observation.checked_at, now)
        || now >= bridge.expires_at
    {
        return Err(serving_denied());
    }
    Ok((bridge, executor, observed, now))
}

fn same_bridge(
    left: &ModuleStaticNativeIngressWorkItem,
    right: &ModuleStaticNativeIngressWorkItem,
) -> bool {
    // Revalidation advances only the DB-clock issue sample, not identity.
    left == &ModuleStaticNativeIngressWorkItem {
        issued_at: left.issued_at,
        ..right.clone()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StoredServingLease {
    pub(super) lease: ModuleStaticNativeServingLease,
    pub(super) executor_id: Uuid,
    operator_id: Uuid,
    trace_id: String,
    correlation_id: Uuid,
    evidence_digest: String,
    launch_plan_digest: String,
    request_digest: String,
    pub(super) authorized_until: DateTime<Utc>,
    pub(super) observed_at: DateTime<Utc>,
    pub(super) last_observation_digest: String,
    pub(super) activation_continuity: bool,
}

impl StoredServingLease {
    /// Immutable Recovery authority for the post-activation marker. Mutable
    /// observation/generation samples are deliberately not part of it.
    pub(super) fn recovery_authority_digest(
        &self,
    ) -> Result<String, ModuleStaticDistributionRolloutError> {
        digest_json(&(
            "rustok.static_distribution.native_recovery_serving.authority",
            self.lease.lease_key,
            self.operator_id,
            self.executor_id,
            &self.trace_id,
            self.correlation_id,
            &self.evidence_digest,
            &self.launch_plan_digest,
            &self.request_digest,
            self.authorized_until,
        ))
        .map_err(promotion_error)
    }
}

pub(super) async fn load_serving_lease(
    tx: &DatabaseTransaction,
    rollout: Uuid,
    key: Uuid,
) -> Result<Option<StoredServingLease>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT executor_id, operator_id, trace_id, correlation_id, evidence_digest, launch_plan_digest, request_digest, authorized_until,
            observed_at, issued_at, expires_at, generation, bridge_json, last_observation_digest, activation_continuity FROM module_static_native_serving_leases
            WHERE rollout_id = {} AND lease_key = {}", backend.placeholder(1), backend.placeholder(2)),
        vec![backend.uuid_value(rollout), backend.uuid_value(key)],
    )).await.map_err(store_error)?;
    row.map(|row| {
        let state = StoredServingLease {
            lease: ModuleStaticNativeServingLease {
                lease_key: key,
                generation: revision_from_row(&row, "generation", false)?,
                bridge: serde_json::from_str(
                    &row.try_get::<String>("", "bridge_json")
                        .map_err(store_error)?,
                )
                .map_err(json_error)?,
                issued_at: backend
                    .datetime_from_row(&row, "issued_at")
                    .map_err(store_error)?,
                expires_at: backend
                    .datetime_from_row(&row, "expires_at")
                    .map_err(store_error)?,
            },
            executor_id: uuid_from_row(&row, "executor_id", backend).map_err(store_error)?,
            operator_id: uuid_from_row(&row, "operator_id", backend).map_err(store_error)?,
            trace_id: row.try_get("", "trace_id").map_err(store_error)?,
            correlation_id: uuid_from_row(&row, "correlation_id", backend).map_err(store_error)?,
            evidence_digest: row.try_get("", "evidence_digest").map_err(store_error)?,
            activation_continuity: row
                .try_get("", "activation_continuity")
                .map_err(store_error)?,
            launch_plan_digest: row.try_get("", "launch_plan_digest").map_err(store_error)?,
            request_digest: row.try_get("", "request_digest").map_err(store_error)?,
            authorized_until: backend
                .datetime_from_row(&row, "authorized_until")
                .map_err(store_error)?,
            last_observation_digest: row
                .try_get("", "last_observation_digest")
                .map_err(store_error)?,
            observed_at: backend
                .datetime_from_row(&row, "observed_at")
                .map_err(store_error)?,
        };
        if state.lease.bridge.boot.rollout_id != rollout
            || key.is_nil()
            || state.executor_id.is_nil()
            || state.operator_id.is_nil()
            || state.correlation_id.is_nil()
            || !valid_text(&state.trace_id, 512)
            || !valid_digest(&state.evidence_digest)
            || !valid_digest(&state.launch_plan_digest)
            || !valid_digest(&state.request_digest)
            || !valid_digest(&state.last_observation_digest)
            || state.observed_at > state.lease.issued_at
            || state.lease.expires_at > state.authorized_until
            || state.authorized_until - state.lease.issued_at
                > chrono::Duration::seconds(MAX_AUTHORIZATION_SECONDS)
            || state.lease.remaining_window().is_none()
        {
            return Err(serving_denied());
        }
        Ok(state)
    })
    .transpose()
}

pub(super) async fn current_serving_time(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    state: &StoredServingLease,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    if let Some(activation) = load_native_activation(tx, state.lease.bridge.boot.rollout_id).await?
    {
        // Only an explicit atomic owner cutover allows the same live lease
        // to cross the Preparing -> Converged boundary.
        validate_serving_continuity(tx, heads, state, &activation, true).await?;
    } else {
        let (plan, executor, _) = load_confirmed_native_boot(tx, &state.lease.bridge.boot).await?;
        if executor != state.executor_id || plan.launch_plan_digest != state.launch_plan_digest {
            return Err(serving_denied());
        }
    }
    live_lease_time(tx, state).await
}

pub(super) async fn current_serving_time_for(
    tx: &DatabaseTransaction,
    heads: &NativeDrainHeads,
    state: &StoredServingLease,
    purpose: ServingPurpose,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    if purpose == ServingPurpose::Update {
        return current_serving_time(tx, heads, state).await;
    }
    // The Recovery channel can never serve a degraded or Update lease.
    if state.lease.bridge.approved_readiness_status != ModuleStaticNativeReadinessStatus::Ok {
        return Err(serving_denied());
    }
    if let Some(activation) = load_native_activation(tx, state.lease.bridge.boot.rollout_id).await?
    {
        super::native_activation::validate_recovery_serving_continuity(
            tx,
            heads,
            state,
            &activation,
            true,
        )
        .await?;
        return live_lease_time(tx, state).await;
    }
    // Until activation, revalidate the historical stopped incumbent and
    // exact retained boot under the same owner heads and live journal.
    let (plan, executor, _) =
        load_confirmed_native_recovery_boot(tx, &state.lease.bridge.boot).await?;
    if executor != state.executor_id || plan.launch_plan_digest != state.launch_plan_digest {
        return Err(serving_denied());
    }
    let now = live_lease_time(tx, state).await?;
    if !state.activation_continuity && now >= state.lease.bridge.expires_at {
        return Err(serving_denied());
    }
    Ok(now)
}

async fn live_lease_time(
    tx: &DatabaseTransaction,
    state: &StoredServingLease,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let now = rollout_lease_database_now(tx)
        .await?
        .max(state.lease.issued_at);
    if state.lease.expires_at > state.authorized_until || state.lease.expires_at <= now {
        return Err(serving_denied());
    }
    Ok(now)
}

fn next_expiry(
    now: DateTime<Utc>,
    horizon: DateTime<Utc>,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    Ok(now
        .checked_add_signed(chrono::Duration::seconds(LEASE_SECONDS))
        .ok_or(ModuleStaticDistributionRolloutError::LeaseOverflow)?
        .min(horizon))
}

pub(super) fn fresh_observation(observed: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    observed <= now && now <= ingress_observation_deadline(observed)
}

pub(super) fn ingress_observation_deadline(observed: DateTime<Utc>) -> DateTime<Utc> {
    observed
        .checked_add_signed(chrono::Duration::seconds(MAX_OBSERVATION_SECONDS))
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
}

fn serving_denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native serving lease is not current".into(),
    )
}

fn json_error(error: serde_json::Error) -> ModuleStaticDistributionRolloutError {
    store_error(sea_orm::DbErr::Type(error.to_string()))
}
