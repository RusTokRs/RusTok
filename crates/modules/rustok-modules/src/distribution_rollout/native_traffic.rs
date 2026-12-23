//! Traffic decision preparation. Neither readiness nor this decision
//! changes rollout phase or publishes ingress.
use super::native_drain::{
    ensure_native_authorization_live, native_drain_transaction, stored_native_deadline,
};
use super::native_workers::load_consumed_native_worker;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticNativeReadinessStatus {
    Ok,
    Degraded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeReadinessObservation {
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub worker_admission_key: Uuid,
    pub loopback_port: u16,
    pub checked_at: DateTime<Utc>,
    pub status: ModuleStaticNativeReadinessStatus,
    pub response_digest: String,
}

impl ModuleStaticNativeReadinessObservation {
    pub const MAX_AGE_SECONDS: i64 = 20;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeTrafficPlan {
    pub plan_digest: String,
    pub workers: ModuleStaticNativeWorkerPlan,
    pub readiness: ModuleStaticNativeReadinessObservation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeTrafficAuthorizationCommand {
    pub expected_plan_digest: String,
    pub readiness: ModuleStaticNativeReadinessObservation,
    /// Digest of independent evidence checked by the trusted authorizer.
    pub attestation_digest: String,
    pub expires_at: DateTime<Utc>,
    pub context: ModuleCommandContext,
}

impl ModuleStaticNativeTrafficAuthorizationCommand {
    pub const MAX_WINDOW_SECONDS: i64 = 10;
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    /// Inspect exact owner facts for a fresh measurement. This does not
    /// authenticate the supervisor's observation or grant any permission.
    pub async fn inspect_native_traffic_plan(
        &self,
        observation: &ModuleStaticNativeReadinessObservation,
    ) -> Result<ModuleStaticNativeTrafficPlan, ModuleStaticDistributionRolloutError> {
        self.inspect_traffic_plan(observation, false).await
    }

    pub async fn inspect_native_recovery_traffic_plan(
        &self,
        observation: &ModuleStaticNativeReadinessObservation,
    ) -> Result<ModuleStaticNativeTrafficPlan, ModuleStaticDistributionRolloutError> {
        self.inspect_traffic_plan(observation, true).await
    }

    async fn inspect_traffic_plan(
        &self,
        observation: &ModuleStaticNativeReadinessObservation,
        recovery: bool,
    ) -> Result<ModuleStaticNativeTrafficPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let (plan, _, _) = current_traffic_plan(&tx, observation, recovery).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Store a separate short-lived decision. The authorizer verifies the
    /// attested exact listener measurement and policy (including whether a
    /// degraded ready response is acceptable). Missing provider means deny.
    /// An exact retry does not change the decision or extend its expiry.
    pub async fn authorize_native_traffic(
        &self,
        command: ModuleStaticNativeTrafficAuthorizationCommand,
    ) -> Result<ModuleStaticNativeTrafficPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_traffic(command, false).await
    }

    pub async fn authorize_native_recovery_traffic(
        &self,
        command: ModuleStaticNativeTrafficAuthorizationCommand,
    ) -> Result<ModuleStaticNativeTrafficPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_traffic(command, true).await
    }

    async fn authorize_traffic(
        &self,
        command: ModuleStaticNativeTrafficAuthorizationCommand,
        recovery: bool,
    ) -> Result<ModuleStaticNativeTrafficPlan, ModuleStaticDistributionRolloutError> {
        validate_observation(&command.readiness)?;
        if !valid_digest(&command.expected_plan_digest)
            || !valid_digest(&command.attestation_digest)
            || command.attestation_digest == command.readiness.response_digest
            || command.attestation_digest == command.readiness.boot.signed_evidence_digest
            || command.context.tenant_id.is_some()
            || command.context.validate().is_err()
            || [
                command.readiness.boot.dispatch_key,
                command.readiness.worker_admission_key,
            ]
            .contains(&command.context.idempotency_key)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        if recovery {
            self.authorizer
                .authorize_native_recovery_traffic_intent(&tx, &command)
                .await?;
        } else {
            self.authorizer
                .authorize_native_traffic_intent(&tx, &command)
                .await?;
        }
        let (plan, now, launch_expiry) =
            current_traffic_plan(&tx, &command.readiness, recovery).await?;
        if command.expected_plan_digest != plan.plan_digest {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        let observation_expiry = command
            .readiness
            .checked_at
            .checked_add_signed(chrono::Duration::seconds(
                ModuleStaticNativeReadinessObservation::MAX_AGE_SECONDS,
            ))
            .ok_or_else(traffic_denied)?;
        if command.expires_at <= now
            || command.expires_at > observation_expiry
            || command.expires_at > launch_expiry
            || command.expires_at - now
                > chrono::Duration::seconds(
                    ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
                )
        {
            return Err(traffic_denied());
        }
        let stored_expiry = persist_traffic_decision(&tx, &command, now).await?;
        if recovery {
            self.authorizer
                .authorize_native_recovery_traffic_intent(&tx, &command)
                .await?;
        } else {
            self.authorizer
                .authorize_native_traffic_intent(&tx, &command)
                .await?;
        }
        let (current, _, current_launch_expiry) =
            current_traffic_plan(&tx, &command.readiness, recovery).await?;
        if current != plan
            || stored_expiry > current_launch_expiry
            || stored_expiry > observation_expiry
        {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        ensure_native_authorization_live(
            &tx,
            stored_expiry,
            ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
        )
        .await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeTrafficCommand {
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub worker_admission_key: Uuid,
    pub decision_key: Uuid,
    pub attestation_digest: String,
    pub loopback_port: u16,
}

/// Local delivery hint after authorization. The application must still
/// consume the exact durable decision; this does not convey ingress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeTrafficHandoff {
    pub observation: ModuleStaticNativeReadinessObservation,
    pub decision_key: Uuid,
    pub attestation_digest: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeTrafficWindow {
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl ModuleStaticNativeTrafficWindow {
    /// Caller subtracts its full measured round trip from this DB-clock
    /// budget and never extends its original monotonic deadline.
    pub fn remaining_window(self) -> Option<std::time::Duration> {
        let remaining = (self.expires_at - self.issued_at).to_std().ok()?;
        (!remaining.is_zero()
            && remaining
                <= std::time::Duration::from_secs(
                    ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS as u64,
                ))
        .then_some(remaining)
    }
}

/// Trusted by the owning application process only. An exact authorization
/// is consumed once on the same paused boot, worker decision and listener.
/// Does not activate the rollout or publish the node in ingress.
pub async fn consume_native_traffic(
    db: &DatabaseConnection,
    command: &ModuleStaticNativeTrafficCommand,
) -> Result<ModuleStaticNativeTrafficWindow, ModuleStaticDistributionRolloutError> {
    native_traffic_window(db, command, true, false).await
}

/// A consumed decision may be checked while its original window is still
/// live. This cannot grant, renew or transfer it. Loss of the current owner
/// plan (including security epoch changes) invalidates it.
pub async fn revalidate_native_traffic(
    db: &DatabaseConnection,
    command: &ModuleStaticNativeTrafficCommand,
) -> Result<ModuleStaticNativeTrafficWindow, ModuleStaticDistributionRolloutError> {
    native_traffic_window(db, command, false, false).await
}

/// Consume an independently signed Recovery decision for this exact process.
pub async fn consume_native_recovery_traffic(
    db: &DatabaseConnection,
    command: &ModuleStaticNativeTrafficCommand,
) -> Result<ModuleStaticNativeTrafficWindow, ModuleStaticDistributionRolloutError> {
    native_traffic_window(db, command, true, true).await
}

/// Check the original non-renewable Recovery window against current owner
/// facts and journal; never admits a previously unconsumed decision.
pub async fn revalidate_native_recovery_traffic(
    db: &DatabaseConnection,
    command: &ModuleStaticNativeTrafficCommand,
) -> Result<ModuleStaticNativeTrafficWindow, ModuleStaticDistributionRolloutError> {
    native_traffic_window(db, command, false, true).await
}

async fn native_traffic_window(
    db: &DatabaseConnection,
    command: &ModuleStaticNativeTrafficCommand,
    consume: bool,
    recovery: bool,
) -> Result<ModuleStaticNativeTrafficWindow, ModuleStaticDistributionRolloutError> {
    let tx = native_drain_transaction(db).await?;
    let (window, _) = load_traffic_window(&tx, command, consume, recovery).await?;
    tx.commit().await.map_err(store_error)?;
    Ok(window)
}

pub(super) async fn load_native_traffic_window(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeTrafficCommand,
    consume: bool,
) -> Result<
    (
        ModuleStaticNativeTrafficWindow,
        ModuleStaticNativeTrafficPlan,
    ),
    ModuleStaticDistributionRolloutError,
> {
    // Ingress and serving callers always stay in the Update domain.
    load_traffic_window(tx, command, consume, false).await
}

/// Owner-internal read of a previously consumed Recovery window.
pub(super) async fn load_live_recovery_traffic_window(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeTrafficCommand,
) -> Result<
    (
        ModuleStaticNativeTrafficWindow,
        ModuleStaticNativeTrafficPlan,
    ),
    ModuleStaticDistributionRolloutError,
> {
    load_traffic_window(tx, command, false, true).await
}

async fn load_traffic_window(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeTrafficCommand,
    consume: bool,
    recovery: bool,
) -> Result<
    (
        ModuleStaticNativeTrafficWindow,
        ModuleStaticNativeTrafficPlan,
    ),
    ModuleStaticDistributionRolloutError,
> {
    if command.decision_key.is_nil()
        || command.loopback_port == 0
        || [command.boot.dispatch_key, command.worker_admission_key].contains(&command.decision_key)
        || !valid_digest(&command.attestation_digest)
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let scope = format!(
        "rollout_id = {} AND idempotency_key = {} AND attestation_digest = {}",
        backend.placeholder(1),
        backend.placeholder(2),
        backend.placeholder(3),
    );
    let values = vec![
        backend.uuid_value(command.boot.rollout_id),
        backend.uuid_value(command.decision_key),
        command.attestation_digest.clone().into(),
    ];
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT plan_digest, observation_json, observed_at, authorized_at, expires_at, consumed_at IS NOT NULL AS consumed, consumed_at
            FROM module_static_native_traffic_authorizations WHERE {scope}"),
        values.clone(),
    )).await.map_err(store_error)?.ok_or_else(traffic_denied)?;
    let stored: String = row.try_get("", "observation_json").map_err(store_error)?;
    let stored_plan: String = row.try_get("", "plan_digest").map_err(store_error)?;
    let observation: ModuleStaticNativeReadinessObservation = serde_json::from_str(&stored)
        .map_err(|error| store_error(sea_orm::DbErr::Type(error.to_string())))?;
    if command.boot != observation.boot
        || command.worker_admission_key != observation.worker_admission_key
        || command.loopback_port != observation.loopback_port
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    let (plan, issued_at, launch_expiry) = current_traffic_plan(tx, &observation, recovery).await?;
    if plan.plan_digest != stored_plan {
        return Err(ModuleStaticDistributionRolloutError::StaleRollout);
    }
    let expires_at = backend
        .datetime_from_row(&row, "expires_at")
        .map_err(store_error)?;
    let already_consumed: bool = row.try_get("", "consumed").map_err(store_error)?;
    let authorized_at = backend
        .datetime_from_row(&row, "authorized_at")
        .map_err(store_error)?;
    let observed_at = backend
        .datetime_from_row(&row, "observed_at")
        .map_err(store_error)?;
    let observation_expiry = observation
        .checked_at
        .checked_add_signed(chrono::Duration::seconds(
            ModuleStaticNativeReadinessObservation::MAX_AGE_SECONDS,
        ))
        .ok_or_else(traffic_denied)?;
    let mut window = ModuleStaticNativeTrafficWindow {
        issued_at,
        expires_at,
    };
    if already_consumed == consume
        || expires_at > launch_expiry
        || expires_at > observation_expiry
        || stored_native_deadline(observation.checked_at, observed_at).is_err()
        || authorized_at < observed_at
        || authorized_at > issued_at
        || expires_at <= authorized_at
        || expires_at - authorized_at
            > chrono::Duration::seconds(
                ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
            )
        || window.remaining_window().is_none()
    {
        return Err(traffic_denied());
    }
    if consume {
        let mut update_values = values.clone();
        update_values.push(backend.datetime_value(issued_at));
        let updated = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_static_native_traffic_authorizations SET consumed_at = {}
                WHERE {scope} AND consumed_at IS NULL",
                    backend.placeholder(4)
                ),
                update_values,
            ))
            .await
            .map_err(store_error)?;
        if updated.rows_affected() != 1 {
            return Err(traffic_denied());
        }
        let persisted = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT plan_digest, observation_json, observed_at, authorized_at, expires_at, consumed_at FROM module_static_native_traffic_authorizations WHERE {scope} AND consumed_at IS NOT NULL"),
            values,
        )).await.map_err(store_error)?.ok_or_else(traffic_denied)?;
        if persisted
            .try_get::<String>("", "plan_digest")
            .map_err(store_error)?
            != stored_plan
            || persisted
                .try_get::<String>("", "observation_json")
                .map_err(store_error)?
                != stored
            || backend
                .datetime_from_row(&persisted, "observed_at")
                .map_err(store_error)?
                != observed_at
            || backend
                .datetime_from_row(&persisted, "authorized_at")
                .map_err(store_error)?
                != authorized_at
            || backend
                .datetime_from_row(&persisted, "expires_at")
                .map_err(store_error)?
                != expires_at
            || backend
                .datetime_from_row(&persisted, "consumed_at")
                .map_err(store_error)?
                != issued_at
        {
            return Err(traffic_denied());
        }
        let (current, checked_at, current_launch_expiry) =
            current_traffic_plan(tx, &observation, recovery).await?;
        if current != plan || expires_at > current_launch_expiry {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        window.issued_at = window.issued_at.max(checked_at);
    } else {
        let consumed_at = backend
            .datetime_from_row(&row, "consumed_at")
            .map_err(store_error)?;
        if consumed_at < authorized_at || consumed_at >= expires_at || consumed_at > issued_at {
            return Err(traffic_denied());
        }
    }
    window.issued_at = window.issued_at.max(rollout_lease_database_now(tx).await?);
    if window.remaining_window().is_none() {
        return Err(traffic_denied());
    }
    Ok((window, plan))
}

fn validate_observation(
    observation: &ModuleStaticNativeReadinessObservation,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if observation.loopback_port == 0
        || observation.worker_admission_key.is_nil()
        || observation.worker_admission_key == observation.boot.dispatch_key
        || !valid_digest(&observation.response_digest)
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn traffic_denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native traffic observation or decision is outside its live window".into(),
    )
}

async fn current_traffic_plan(
    tx: &DatabaseTransaction,
    observation: &ModuleStaticNativeReadinessObservation,
    recovery: bool,
) -> Result<
    (ModuleStaticNativeTrafficPlan, DateTime<Utc>, DateTime<Utc>),
    ModuleStaticDistributionRolloutError,
> {
    validate_observation(observation)?;
    if recovery && observation.status != ModuleStaticNativeReadinessStatus::Ok {
        return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery traffic requires an OK observation".into(),
        ));
    }
    let (workers, launch_expiry, consumed_at) = load_consumed_native_worker(
        tx,
        &observation.boot,
        observation.worker_admission_key,
        recovery,
    )
    .await?;
    let now = rollout_lease_database_now(tx).await?;
    if observation.checked_at < consumed_at
        || observation.checked_at > now
        || now - observation.checked_at
            >= chrono::Duration::seconds(ModuleStaticNativeReadinessObservation::MAX_AGE_SECONDS)
        || now >= launch_expiry
    {
        return Err(traffic_denied());
    }
    let plan_digest = digest_json(&(
        if recovery {
            "rustok.static_distribution.native_recovery_traffic"
        } else {
            "rustok.static_distribution.native_traffic"
        },
        &workers.plan_digest,
        observation,
    ))
    .map_err(promotion_error)?;
    Ok((
        ModuleStaticNativeTrafficPlan {
            plan_digest,
            workers,
            readiness: observation.clone(),
        },
        now,
        launch_expiry,
    ))
}

async fn persist_traffic_decision(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeTrafficAuthorizationCommand,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let request_digest =
        crate::idempotency::semantic_request_digest(command).map_err(promotion_error)?;
    let observation = serde_json::to_string(&command.readiness)
        .map_err(|err| store_error(sea_orm::DbErr::Type(err.to_string())))?;
    let values = (1..=12)
        .map(|i| backend.placeholder(i))
        .collect::<Vec<_>>()
        .join(", ");
    let rollout = command.readiness.boot.rollout_id;
    let inserted = tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("INSERT INTO module_static_native_traffic_authorizations (
            rollout_id, plan_digest, request_digest, idempotency_key, actor_id, trace_id,
            correlation_id, observation_json, attestation_digest, observed_at, authorized_at, expires_at
        ) VALUES ({values}) ON CONFLICT DO NOTHING"),
        vec![
            backend.uuid_value(rollout), command.expected_plan_digest.clone().into(),
            request_digest.clone().into(), backend.uuid_value(command.context.idempotency_key),
            backend.uuid_value(command.context.actor_id), command.context.trace_id.clone().into(),
            backend.uuid_value(command.context.correlation_id), observation.clone().into(),
            command.attestation_digest.clone().into(), backend.datetime_value(command.readiness.checked_at),
            backend.datetime_value(now), backend.datetime_value(command.expires_at),
        ],
    )).await.map_err(store_error)?;
    if inserted.rows_affected() > 1 {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    let previous = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, actor_id, trace_id, correlation_id, plan_digest, observation_json, attestation_digest, observed_at, authorized_at, expires_at FROM module_static_native_traffic_authorizations
            WHERE rollout_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                backend.uuid_value(rollout),
                backend.uuid_value(command.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if let Some(row) = previous
        && row
            .try_get::<String>("", "request_digest")
            .map_err(store_error)?
            == request_digest
        && row.try_get::<String>("", "trace_id").map_err(store_error)? == command.context.trace_id
        && uuid_from_row(&row, "actor_id", backend).map_err(store_error)?
            == command.context.actor_id
        && uuid_from_row(&row, "correlation_id", backend).map_err(store_error)?
            == command.context.correlation_id
        && row
            .try_get::<String>("", "plan_digest")
            .map_err(store_error)?
            == command.expected_plan_digest
        && row
            .try_get::<String>("", "observation_json")
            .map_err(store_error)?
            == observation
        && row
            .try_get::<String>("", "attestation_digest")
            .map_err(store_error)?
            == command.attestation_digest
    {
        let expiry = stored_native_deadline(
            command.expires_at,
            backend
                .datetime_from_row(&row, "expires_at")
                .map_err(store_error)?,
        )?;
        let observed_at = stored_native_deadline(
            command.readiness.checked_at,
            backend
                .datetime_from_row(&row, "observed_at")
                .map_err(store_error)?,
        )?;
        let authorized_at = backend
            .datetime_from_row(&row, "authorized_at")
            .map_err(store_error)?;
        if authorized_at < observed_at
            || authorized_at >= expiry
            || expiry - authorized_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
                )
            || (inserted.rows_affected() == 1 && authorized_at != now)
        {
            return Err(traffic_denied());
        }
        return Ok(expiry);
    }
    Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
}
