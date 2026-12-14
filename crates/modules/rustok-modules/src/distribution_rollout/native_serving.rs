//! Control-plane lease for sustained candidate ingress. It does not open
//! routes or advance rollout state. An expired lease can never be revived.
use super::native_drain::native_drain_transaction;
use super::native_ingress::load_ingress_dispatch;
use super::native_launch::load_confirmed_native_boot;
use super::*;

const LEASE_SECONDS: i64 = 5;
const MAX_AUTHORIZATION_SECONDS: i64 = 300;
const MAX_OBSERVATION_SECONDS: i64 = 3;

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
    /// The operator can issue a single independently approved lease only
    /// while the exact original ingress observation and admission are live.
    /// Retrying the same decision cannot extend the window.
    pub async fn authorize_native_serving(
        &self,
        command: ModuleStaticNativeServingAuthorizationCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        let ingress = &command.ingress;
        let key = command.context.idempotency_key;
        if !valid_digest(&command.evidence_digest)
            || !valid_digest(&ingress.evidence_digest)
            || command.evidence_digest == ingress.evidence_digest
            || [ingress.publication_key, ingress.dispatch_key].contains(&key)
            || command.context.tenant_id.is_some()
            || command.context.validate().is_err()
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        self.authorizer
            .authorize_native_serving_intent(&tx, &command)
            .await?;
        let (bridge, _) = load_ingress_dispatch(
            &tx,
            ModuleStaticNativeIngressClaimCommand {
                rollout_id: ingress.rollout_id,
                publication_key: ingress.publication_key,
                dispatch_key: ingress.dispatch_key,
                node_id: command.node_id.clone(),
                actor_id: command.executor_id,
            },
            false,
        )
        .await?
        .ok_or_else(serving_denied)?;
        if ingress.valid_until != bridge.expires_at
            || [
                bridge.traffic_decision_key,
                bridge.worker_admission_key,
                bridge.boot.dispatch_key,
            ]
            .contains(&key)
        {
            return Err(serving_denied());
        }
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let row = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT recorded_at, observed_at FROM module_static_native_ingress_observations
                WHERE rollout_id = {} AND dispatch_key = {} AND evidence_digest = {} AND actor_id = {}",
                backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4)),
            vec![backend.uuid_value(ingress.rollout_id), backend.uuid_value(ingress.dispatch_key),
                ingress.evidence_digest.clone().into(), backend.uuid_value(command.executor_id)],
        )).await.map_err(store_error)?.ok_or_else(serving_denied)?;
        let observed = backend
            .datetime_from_row(&row, "observed_at")
            .map_err(store_error)?;
        let now = rollout_lease_database_now(&tx).await?;
        if backend
            .datetime_from_row(&row, "recorded_at")
            .map_err(store_error)?
            != ingress.recorded_at
            || !fresh_observation(observed, now)
            || now >= bridge.expires_at
            || command.authorized_until <= now
            || command.authorized_until - now > chrono::Duration::seconds(MAX_AUTHORIZATION_SECONDS)
        {
            return Err(serving_denied());
        }
        let (launch, _, _) = load_confirmed_native_boot(&tx, &bridge.boot).await?;
        let digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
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
                backend.uuid_value(command.executor_id), digest.clone().into(), command.evidence_digest.into(),
                launch.launch_plan_digest.into(), serde_json::to_string(&bridge).map_err(json_error)?.into(),
                ingress.evidence_digest.clone().into(),
                backend.datetime_value(observed), backend.datetime_value(now), backend.datetime_value(expiry),
                backend.datetime_value(command.authorized_until)],
        )).await.map_err(store_error)?;
        let lease = if insert.rows_affected() == 1 {
            ModuleStaticNativeServingLease {
                lease_key: key,
                generation: 1,
                bridge,
                issued_at: now,
                expires_at: expiry,
            }
        } else {
            let prior = load_serving_lease(&tx, ingress.rollout_id, key)
                .await?
                .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?;
            if prior.request_digest != digest || prior.lease.generation != 1 {
                return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
            }
            if prior.lease.expires_at <= now {
                return Err(serving_denied());
            }
            prior.lease
        };
        tx.commit().await.map_err(store_error)?;
        Ok(lease)
    }

    pub(super) async fn read_authenticated_native_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let state = load_serving_lease(&tx, command.rollout_id, command.lease_key)
            .await?
            .ok_or_else(serving_denied)?;
        if state.executor_id != command.executor_id
            || state.lease.bridge.boot.node_id != command.node_id
        {
            return Err(serving_denied());
        }
        let now = current_serving_time(&tx, &state).await?;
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
        let observation = &command.observation;
        let tx = native_drain_transaction(&self.db).await?;
        let state = load_serving_lease(&tx, observation.rollout_id, command.lease_key)
            .await?
            .ok_or_else(serving_denied)?;
        let bridge = &state.lease.bridge;
        if state.executor_id != command.executor_id
            || bridge.boot.node_id != command.node_id
            || command.expected_generation != state.lease.generation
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
        let now = current_serving_time(&tx, &state).await?;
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
            "rustok.static_distribution.native_serving.renew",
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
                backend.datetime_value(now), backend.datetime_value(expiry), proof.into(),
                backend.uuid_value(observation.rollout_id), backend.uuid_value(command.lease_key),
                revision_value(command.expected_generation)?],
        )).await.map_err(store_error)?;
        if updated.rows_affected() != 1 {
            return Err(serving_denied());
        }
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleStaticNativeServingLease {
            generation,
            issued_at: now,
            expires_at: expiry,
            ..state.lease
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
    let tx = native_drain_transaction(db).await?;
    let state = load_serving_lease(&tx, boot.rollout_id, lease_key)
        .await?
        .ok_or_else(serving_denied)?;
    if state.lease.bridge.boot != *boot || state.lease.bridge.backend_port != backend_port {
        return Err(serving_denied());
    }
    let now = current_serving_time(&tx, &state).await?;
    tx.commit().await.map_err(store_error)?;
    Ok(ModuleStaticNativeServingLease {
        issued_at: now,
        ..state.lease
    })
}

struct StoredServingLease {
    lease: ModuleStaticNativeServingLease,
    executor_id: Uuid,
    launch_plan_digest: String,
    request_digest: String,
    authorized_until: DateTime<Utc>,
    observed_at: DateTime<Utc>,
}

async fn load_serving_lease(
    tx: &DatabaseTransaction,
    rollout: Uuid,
    key: Uuid,
) -> Result<Option<StoredServingLease>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT executor_id, launch_plan_digest, request_digest, authorized_until,
            observed_at, issued_at, expires_at, generation, bridge_json FROM module_static_native_serving_leases
            WHERE rollout_id = {} AND lease_key = {}", backend.placeholder(1), backend.placeholder(2)),
        vec![backend.uuid_value(rollout), backend.uuid_value(key)],
    )).await.map_err(store_error)?;
    row.map(|row| {
        Ok(StoredServingLease {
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
            launch_plan_digest: row.try_get("", "launch_plan_digest").map_err(store_error)?,
            request_digest: row.try_get("", "request_digest").map_err(store_error)?,
            authorized_until: backend
                .datetime_from_row(&row, "authorized_until")
                .map_err(store_error)?,
            observed_at: backend
                .datetime_from_row(&row, "observed_at")
                .map_err(store_error)?,
        })
    })
    .transpose()
}

async fn current_serving_time(
    tx: &DatabaseTransaction,
    state: &StoredServingLease,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    // Recompute the owner plan and epoch. No reliance on the historical
    // ingress or launch deadline: the separately authorized window is now
    // the fence. Any change to the pre-Active owner plan still denies.
    let (plan, executor, _) = load_confirmed_native_boot(tx, &state.lease.bridge.boot).await?;
    let now = rollout_lease_database_now(tx).await?;
    if executor != state.executor_id
        || plan.launch_plan_digest != state.launch_plan_digest
        || state.lease.expires_at > state.authorized_until
        || state.lease.expires_at <= now
    {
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

fn fresh_observation(observed: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    observed <= now && now - observed <= chrono::Duration::seconds(MAX_OBSERVATION_SECONDS)
}

fn serving_denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native serving lease is not current".into(),
    )
}

fn json_error(error: serde_json::Error) -> ModuleStaticDistributionRolloutError {
    store_error(sea_orm::DbErr::Type(error.to_string()))
}
