//! Separate publication of a single-host ingress bridge; never an Active report.
use super::native_drain::{
    ensure_native_authorization_live, native_drain_transaction, stored_native_deadline,
};
use super::native_traffic::{load_live_recovery_traffic_window, load_native_traffic_window};
use super::*;

#[derive(Clone, Copy)]
enum IngressPurpose {
    Update,
    Recovery {
        expected_parent_expiry: Option<DateTime<Utc>>,
    },
}

impl IngressPurpose {
    fn authorization(parent_expiry: Option<DateTime<Utc>>) -> Self {
        match parent_expiry {
            Some(expiry) => Self::Recovery {
                expected_parent_expiry: Some(expiry),
            },
            None => Self::Update,
        }
    }
}

const RECOVERY_DISPATCH: IngressPurpose = IngressPurpose::Recovery {
    expected_parent_expiry: None,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeIngressPlan {
    pub plan_digest: String,
    pub traffic: ModuleStaticNativeTrafficPlan,
    /// The supported bind address is implicit and fixed to IPv4 loopback.
    pub ingress_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeIngressAuthorizationCommand {
    pub traffic: ModuleStaticNativeTrafficCommand,
    pub ingress_port: u16,
    pub expected_plan_digest: String,
    pub evidence_digest: String,
    pub expires_at: DateTime<Utc>,
    pub context: ModuleCommandContext,
}

/// Exact node-local request after the retained PID acknowledges local
/// traffic. The owner rechecks consumption; this file is not authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeIngressRequest {
    pub traffic: ModuleStaticNativeTrafficCommand,
    pub ingress_port: u16,
    pub traffic_expires_at: DateTime<Utc>,
}

/// Local delivery hint. The executor still claims this publication via
/// execution mTLS before binding the separate loopback port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeIngressHandoff {
    pub request: ModuleStaticNativeIngressRequest,
    pub publication_key: Uuid,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeIngressClaimCommand {
    pub rollout_id: Uuid,
    pub publication_key: Uuid,
    pub dispatch_key: Uuid,
    /// Only from the execution transport, never caller JSON.
    pub node_id: String,
    pub actor_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeIngressWorkItem {
    pub publication_key: Uuid,
    pub dispatch_key: Uuid,
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub traffic_decision_key: Uuid,
    pub worker_admission_key: Uuid,
    pub ingress_port: u16,
    pub backend_port: u16,
    pub approved_readiness_status: ModuleStaticNativeReadinessStatus,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl ModuleStaticNativeIngressWorkItem {
    pub fn remaining_window(&self) -> Option<std::time::Duration> {
        ModuleStaticNativeTrafficWindow {
            issued_at: self.issued_at,
            expires_at: self.expires_at,
        }
        .remaining_window()
    }
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    pub async fn inspect_native_ingress_plan(
        &self,
        traffic: &ModuleStaticNativeTrafficCommand,
        port: u16,
    ) -> Result<ModuleStaticNativeIngressPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let (plan, _) = load_ingress_plan(&tx, traffic, port).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    pub async fn inspect_native_recovery_ingress_plan(
        &self,
        request: &ModuleStaticNativeIngressRequest,
    ) -> Result<ModuleStaticNativeIngressPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let (plan, _) = load_ingress_plan_for(
            &tx,
            &request.traffic,
            request.ingress_port,
            IngressPurpose::authorization(Some(request.traffic_expires_at)),
        )
        .await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// One independently authorized publication, bounded by the already
    /// consumed application admission. Never extends it or changes phase.
    pub async fn authorize_native_ingress(
        &self,
        command: ModuleStaticNativeIngressAuthorizationCommand,
    ) -> Result<ModuleStaticNativeIngressPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_ingress(command, None).await
    }

    pub async fn authorize_native_recovery_ingress(
        &self,
        command: ModuleStaticNativeIngressAuthorizationCommand,
        traffic_expires_at: DateTime<Utc>,
    ) -> Result<ModuleStaticNativeIngressPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_ingress(command, Some(traffic_expires_at))
            .await
    }

    async fn authorize_ingress(
        &self,
        command: ModuleStaticNativeIngressAuthorizationCommand,
        recovery_traffic_expires_at: Option<DateTime<Utc>>,
    ) -> Result<ModuleStaticNativeIngressPlan, ModuleStaticDistributionRolloutError> {
        let key = command.context.idempotency_key;
        if !valid_digest(&command.expected_plan_digest)
            || !valid_digest(&command.evidence_digest)
            || command.evidence_digest == command.traffic.attestation_digest
            || command.evidence_digest == command.traffic.boot.signed_evidence_digest
            || command.context.tenant_id.is_some()
            || command.context.validate().is_err()
            || [
                command.traffic.boot.dispatch_key,
                command.traffic.worker_admission_key,
                command.traffic.decision_key,
            ]
            .contains(&key)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        if recovery_traffic_expires_at.is_some() {
            self.authorizer
                .authorize_native_recovery_ingress_intent(&tx, &command)
                .await?;
        } else {
            self.authorizer
                .authorize_native_ingress_intent(&tx, &command)
                .await?;
        }
        let (plan, window) = load_ingress_plan_for(
            &tx,
            &command.traffic,
            command.ingress_port,
            IngressPurpose::authorization(recovery_traffic_expires_at),
        )
        .await?;
        if plan.plan_digest != command.expected_plan_digest {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        if command.expires_at <= window.issued_at || command.expires_at > window.expires_at {
            return Err(ingress_denied());
        }
        let stored_expiry = persist_ingress(&tx, &command, window.issued_at).await?;
        if recovery_traffic_expires_at.is_some() {
            self.authorizer
                .authorize_native_recovery_ingress_intent(&tx, &command)
                .await?;
        } else {
            self.authorizer
                .authorize_native_ingress_intent(&tx, &command)
                .await?;
        }
        let (current, current_window) = load_ingress_plan_for(
            &tx,
            &command.traffic,
            command.ingress_port,
            IngressPurpose::authorization(recovery_traffic_expires_at),
        )
        .await?;
        if current != plan || stored_expiry > current_window.expires_at {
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

    pub(super) async fn claim_authenticated_native_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.claim_ingress_for(command, IngressPurpose::Update)
            .await
    }

    pub(super) async fn claim_authenticated_native_recovery_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.claim_ingress_for(command, RECOVERY_DISPATCH).await
    }

    async fn claim_ingress_for(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
        purpose: IngressPurpose,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        let tx = native_drain_transaction(&self.db).await?;
        let dispatch = load_ingress_dispatch_for(&tx, command, true, purpose).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(dispatch.map(|(work, _)| work))
    }

    pub(super) async fn record_authenticated_native_ingress(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        self.record_ingress_for(command, IngressPurpose::Update)
            .await
    }

    pub(super) async fn record_authenticated_native_recovery_ingress(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        self.record_ingress_for(command, RECOVERY_DISPATCH).await
    }

    async fn record_ingress_for(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
        purpose: IngressPurpose,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        let observation = &command.observation;
        if observation.process_id == 0
            || observation.ingress_port == 0
            || observation.backend_port == 0
            || observation.ingress_port == observation.backend_port
            || !valid_digest(&observation.serving_body_digest)
            || !valid_digest(&observation.readiness_body_digest)
            || observation.serving_body_digest == observation.readiness_body_digest
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        let claim = ModuleStaticNativeIngressClaimCommand {
            rollout_id: observation.rollout_id,
            publication_key: observation.publication_key,
            dispatch_key: observation.dispatch_key,
            node_id: command.node_id,
            actor_id: command.actor_id,
        };
        let (work, dispatched_at) = load_ingress_dispatch_for(&tx, claim.clone(), false, purpose)
            .await?
            .ok_or_else(ingress_denied)?;
        if observation.process_id != work.boot.process_id
            || observation.ingress_port != work.ingress_port
            || observation.backend_port != work.backend_port
        {
            return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
        }
        if work.approved_readiness_status == ModuleStaticNativeReadinessStatus::Ok
            && observation.readiness_status != ModuleStaticNativeReadinessStatus::Ok
        {
            return Err(ingress_denied());
        }
        if observation.checked_at < dispatched_at
            || observation.checked_at > work.issued_at
            || work.issued_at - observation.checked_at > chrono::Duration::seconds(3)
        {
            return Err(ingress_denied());
        }
        let digest = ingress_observation_digest(
            &work,
            command.actor_id,
            observation,
            matches!(purpose, IngressPurpose::Recovery { .. }),
        )?;
        let recorded_at =
            persist_observation(&tx, observation, command.actor_id, &digest, work.issued_at)
                .await?;
        let (current, current_dispatched_at) =
            load_ingress_dispatch_for(&tx, claim, false, purpose)
                .await?
                .ok_or_else(ingress_denied)?;
        if current_dispatched_at != dispatched_at
            || (ModuleStaticNativeIngressWorkItem {
                issued_at: work.issued_at,
                ..current
            }) != work
        {
            return Err(ingress_denied());
        }
        let checked_at = ensure_native_authorization_live(
            &tx,
            work.expires_at,
            ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
        )
        .await?;
        if checked_at.max(work.issued_at) - observation.checked_at > chrono::Duration::seconds(3)
            || recorded_at < crate::backend::align_to_storage_precision(observation.checked_at)
            || recorded_at >= work.expires_at
        {
            return Err(ingress_denied());
        }
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleStaticNativeIngressObservationReceipt {
            rollout_id: observation.rollout_id,
            publication_key: observation.publication_key,
            dispatch_key: observation.dispatch_key,
            evidence_digest: digest,
            recorded_at,
            valid_until: work.expires_at,
        })
    }
}

/// Correlates two HTTP measurements made through the admitted bridge, not
/// a direct application probe. Caller is the exact authenticated executor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeIngressObservation {
    pub rollout_id: Uuid,
    pub publication_key: Uuid,
    pub dispatch_key: Uuid,
    pub process_id: u32,
    pub ingress_port: u16,
    pub backend_port: u16,
    pub checked_at: DateTime<Utc>,
    pub serving_body_digest: String,
    pub readiness_body_digest: String,
    pub readiness_status: ModuleStaticNativeReadinessStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeIngressObservationCommand {
    pub observation: ModuleStaticNativeIngressObservation,
    pub node_id: String,
    pub actor_id: Uuid,
}

/// Historical proof only. It is not a renewable serving lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeIngressObservationReceipt {
    pub rollout_id: Uuid,
    pub publication_key: Uuid,
    pub dispatch_key: Uuid,
    pub evidence_digest: String,
    pub recorded_at: DateTime<Utc>,
    pub valid_until: DateTime<Utc>,
}

pub(super) async fn load_ingress_dispatch(
    tx: &DatabaseTransaction,
    command: ModuleStaticNativeIngressClaimCommand,
    permit_new: bool,
) -> Result<
    Option<(ModuleStaticNativeIngressWorkItem, DateTime<Utc>)>,
    ModuleStaticDistributionRolloutError,
> {
    load_ingress_dispatch_for(tx, command, permit_new, IngressPurpose::Update).await
}

/// Internal read-only Recovery lookup. This cannot claim a publication.
pub(super) async fn load_recovery_ingress_dispatch(
    tx: &DatabaseTransaction,
    command: ModuleStaticNativeIngressClaimCommand,
) -> Result<
    Option<(ModuleStaticNativeIngressWorkItem, DateTime<Utc>)>,
    ModuleStaticDistributionRolloutError,
> {
    load_ingress_dispatch_for(tx, command, false, RECOVERY_DISPATCH).await
}

async fn load_ingress_dispatch_for(
    tx: &DatabaseTransaction,
    command: ModuleStaticNativeIngressClaimCommand,
    permit_new: bool,
    purpose: IngressPurpose,
) -> Result<
    Option<(ModuleStaticNativeIngressWorkItem, DateTime<Utc>)>,
    ModuleStaticDistributionRolloutError,
> {
    if command.rollout_id.is_nil()
        || command.publication_key.is_nil()
        || command.dispatch_key.is_nil()
        || command.dispatch_key == command.publication_key
        || command.actor_id.is_nil()
        || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let scope = format!(
        "rollout_id = {} AND publication_key = {}",
        backend.placeholder(1),
        backend.placeholder(2)
    );
    let values = vec![
        backend.uuid_value(command.rollout_id),
        backend.uuid_value(command.publication_key),
    ];
    let Some(row) = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT plan_digest, dispatch_key, dispatched_at, ingress_port, traffic_command_json, authorized_at, expires_at
                FROM module_static_native_ingress_authorizations WHERE {scope}"),
            values.clone(),
        )).await.map_err(store_error)? else { return Ok(None); };
    let traffic: ModuleStaticNativeTrafficCommand = serde_json::from_str(
        &row.try_get::<String>("", "traffic_command_json")
            .map_err(store_error)?,
    )
    .map_err(json_store_error)?;
    let port = u16::try_from(
        row.try_get::<i32>("", "ingress_port")
            .map_err(store_error)?,
    )
    .map_err(|_| ingress_denied())?;
    let expires_at = backend
        .datetime_from_row(&row, "expires_at")
        .map_err(store_error)?;
    let authorized_at = backend
        .datetime_from_row(&row, "authorized_at")
        .map_err(store_error)?;
    let (plan, window) = match load_ingress_plan_for(tx, &traffic, port, purpose).await {
        Ok(current) => current,
        Err(
            ModuleStaticDistributionRolloutError::AuthorizationDenied(_)
            | ModuleStaticDistributionRolloutError::StaleRollout
            | ModuleStaticDistributionRolloutError::ClaimConflict
            | ModuleStaticDistributionRolloutError::InvalidTransition
            | ModuleStaticDistributionRolloutError::InvalidTopology,
        ) => return Ok(None),
        Err(error) => return Err(error),
    };
    if traffic.boot.rollout_id != command.rollout_id
        || traffic.boot.node_id != command.node_id
        || plan.traffic.workers.executor_actor_id != command.actor_id
        || plan.plan_digest
            != row
                .try_get::<String>("", "plan_digest")
                .map_err(store_error)?
        || authorized_at > window.issued_at
        || expires_at <= authorized_at
        || expires_at - authorized_at
            > chrono::Duration::seconds(
                ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
            )
        || expires_at <= window.issued_at
        || expires_at > window.expires_at
        || [
            traffic.boot.dispatch_key,
            traffic.worker_admission_key,
            traffic.decision_key,
        ]
        .contains(&command.dispatch_key)
    {
        return Ok(None);
    }
    let (dispatched_at, wrote_dispatch) = match optional_uuid_from_row(
        &row,
        "dispatch_key",
        backend,
    )? {
        Some(key) if key != command.dispatch_key => return Ok(None),
        Some(_) => (
            backend
                .datetime_from_row(&row, "dispatched_at")
                .map_err(store_error)?,
            false,
        ),
        None if !permit_new => return Ok(None),
        None => {
            let mut update_values = values.clone();
            update_values.push(backend.uuid_value(command.dispatch_key));
            update_values.push(backend.datetime_value(window.issued_at));
            let updated = tx.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("UPDATE module_static_native_ingress_authorizations SET dispatch_key = {}, dispatched_at = {}
                        WHERE {scope} AND dispatch_key IS NULL", backend.placeholder(3), backend.placeholder(4)),
                    update_values,
                )).await.map_err(store_error)?;
            if updated.rows_affected() != 1 {
                return Err(ingress_denied());
            }
            (window.issued_at, true)
        }
    };
    let persisted = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT plan_digest, dispatch_key, dispatched_at, ingress_port, traffic_command_json, authorized_at, expires_at FROM module_static_native_ingress_authorizations WHERE {scope}"),
        values,
    )).await.map_err(store_error)?.ok_or_else(ingress_denied)?;
    if optional_uuid_from_row(&persisted, "dispatch_key", backend)? != Some(command.dispatch_key)
        || backend
            .datetime_from_row(&persisted, "dispatched_at")
            .map_err(store_error)?
            != dispatched_at
        || backend
            .datetime_from_row(&persisted, "expires_at")
            .map_err(store_error)?
            != expires_at
        || backend
            .datetime_from_row(&persisted, "authorized_at")
            .map_err(store_error)?
            != authorized_at
        || persisted
            .try_get::<String>("", "plan_digest")
            .map_err(store_error)?
            != plan.plan_digest
        || persisted
            .try_get::<String>("", "traffic_command_json")
            .map_err(store_error)?
            != row
                .try_get::<String>("", "traffic_command_json")
                .map_err(store_error)?
        || persisted
            .try_get::<i32>("", "ingress_port")
            .map_err(store_error)?
            != i32::from(port)
        || dispatched_at < authorized_at
        || dispatched_at >= expires_at
    {
        return Err(ingress_denied());
    }
    // Read/replay already loaded the current parent under the owner locks
    // and compared the exact persisted dispatch. Only a new write requires
    // re-running the full parent plan; all paths still sample the final clock.
    let mut issued_at = window.issued_at;
    if wrote_dispatch {
        let (current, current_window) = load_ingress_plan_for(tx, &traffic, port, purpose).await?;
        if current != plan || expires_at > current_window.expires_at {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        issued_at = issued_at.max(current_window.issued_at);
    }
    issued_at = issued_at.max(rollout_lease_database_now(tx).await?);
    if issued_at >= expires_at || dispatched_at > issued_at {
        return if wrote_dispatch {
            Err(ingress_denied())
        } else {
            Ok(None)
        };
    }
    Ok(Some((
        ModuleStaticNativeIngressWorkItem {
            publication_key: command.publication_key,
            dispatch_key: command.dispatch_key,
            boot: traffic.boot,
            traffic_decision_key: traffic.decision_key,
            worker_admission_key: traffic.worker_admission_key,
            ingress_port: port,
            backend_port: traffic.loopback_port,
            approved_readiness_status: plan.traffic.readiness.status,
            issued_at,
            expires_at,
        },
        dispatched_at,
    )))
}

pub(super) fn ingress_observation_digest(
    work: &ModuleStaticNativeIngressWorkItem,
    actor_id: Uuid,
    observation: &ModuleStaticNativeIngressObservation,
    recovery: bool,
) -> Result<String, ModuleStaticDistributionRolloutError> {
    digest_json(&(
        if recovery {
            "rustok.static_distribution.native_recovery_ingress_observations"
        } else {
            "rustok.static_distribution.native_ingress_observations"
        },
        &work.boot,
        work.traffic_decision_key,
        work.worker_admission_key,
        actor_id,
        observation,
    ))
    .map_err(promotion_error)
}

async fn persist_observation(
    tx: &DatabaseTransaction,
    observation: &ModuleStaticNativeIngressObservation,
    actor_id: Uuid,
    digest: &str,
    recorded_at: DateTime<Utc>,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let values = (1..=7)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let observation_json = serde_json::to_string(observation).map_err(json_store_error)?;
    let insert = tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("INSERT INTO module_static_native_ingress_observations (
            rollout_id, dispatch_key, actor_id, evidence_digest, observation_json, observed_at, recorded_at
        ) VALUES ({values}) ON CONFLICT DO NOTHING"),
        vec![backend.uuid_value(observation.rollout_id), backend.uuid_value(observation.dispatch_key),
            backend.uuid_value(actor_id), digest.to_owned().into(),
            observation_json.clone().into(),
            backend.datetime_value(observation.checked_at), backend.datetime_value(recorded_at)],
    )).await.map_err(store_error)?;
    if insert.rows_affected() > 1 {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    let previous = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT observation_json, observed_at, recorded_at FROM module_static_native_ingress_observations
            WHERE rollout_id = {} AND dispatch_key = {} AND actor_id = {} AND evidence_digest = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4)
            ),
            vec![
                backend.uuid_value(observation.rollout_id),
                backend.uuid_value(observation.dispatch_key),
                backend.uuid_value(actor_id),
                digest.to_owned().into(),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?;
    let stored_at = backend
        .datetime_from_row(&previous, "recorded_at")
        .map_err(store_error)?;
    let observed_at = stored_native_deadline(
        observation.checked_at,
        backend
            .datetime_from_row(&previous, "observed_at")
            .map_err(store_error)?,
    )?;
    if previous
        .try_get::<String>("", "observation_json")
        .map_err(store_error)?
        != observation_json
        || stored_at < observed_at
        || stored_at > recorded_at
        || (insert.rows_affected() == 1 && stored_at != recorded_at)
    {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(stored_at)
}

async fn load_ingress_plan(
    tx: &DatabaseTransaction,
    traffic: &ModuleStaticNativeTrafficCommand,
    port: u16,
) -> Result<
    (
        ModuleStaticNativeIngressPlan,
        ModuleStaticNativeTrafficWindow,
    ),
    ModuleStaticDistributionRolloutError,
> {
    // Update executor and serving callers cannot claim Recovery publications.
    load_ingress_plan_for(tx, traffic, port, IngressPurpose::Update).await
}

async fn load_ingress_plan_for(
    tx: &DatabaseTransaction,
    traffic: &ModuleStaticNativeTrafficCommand,
    port: u16,
    purpose: IngressPurpose,
) -> Result<
    (
        ModuleStaticNativeIngressPlan,
        ModuleStaticNativeTrafficWindow,
    ),
    ModuleStaticDistributionRolloutError,
> {
    if port == 0 || port == traffic.loopback_port {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let (window, plan, plan_digest) = if let IngressPurpose::Recovery {
        expected_parent_expiry,
    } = purpose
    {
        let (window, plan) = load_live_recovery_traffic_window(tx, traffic).await?;
        if expected_parent_expiry
            .is_some_and(|expiry| expiry.timestamp_micros() != window.expires_at.timestamp_micros())
        {
            return Err(ingress_denied());
        }
        let digest = digest_json(&(
            "rustok.static_distribution.native_recovery_ingress",
            "127.0.0.1",
            port,
            traffic,
            &plan.plan_digest,
            window.expires_at,
        ))
        .map_err(promotion_error)?;
        (window, plan, digest)
    } else {
        let (window, plan) = load_native_traffic_window(tx, traffic, false).await?;
        let digest = digest_json(&(
            "rustok.static_distribution.native_ingress",
            "127.0.0.1",
            port,
            traffic,
            &plan.plan_digest,
        ))
        .map_err(promotion_error)?;
        (window, plan, digest)
    };
    Ok((
        ModuleStaticNativeIngressPlan {
            plan_digest,
            traffic: plan,
            ingress_port: port,
        },
        window,
    ))
}

fn ingress_denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native ingress publication is not live".into(),
    )
}

fn json_store_error(error: serde_json::Error) -> ModuleStaticDistributionRolloutError {
    store_error(sea_orm::DbErr::Type(error.to_string()))
}

async fn persist_ingress(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeIngressAuthorizationCommand,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let digest = crate::idempotency::semantic_request_digest(command).map_err(promotion_error)?;
    let values = (1..=12)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let rollout = command.traffic.boot.rollout_id;
    let key = command.context.idempotency_key;
    let traffic_json = serde_json::to_string(&command.traffic).map_err(json_store_error)?;
    let row = tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("INSERT INTO module_static_native_ingress_authorizations (
            rollout_id, publication_key, actor_id, trace_id, correlation_id, request_digest,
            plan_digest, ingress_port, traffic_command_json, evidence_digest, authorized_at, expires_at
        ) VALUES ({values}) ON CONFLICT DO NOTHING"),
        vec![backend.uuid_value(rollout), backend.uuid_value(key),
            backend.uuid_value(command.context.actor_id), command.context.trace_id.clone().into(),
            backend.uuid_value(command.context.correlation_id), digest.clone().into(),
            command.expected_plan_digest.clone().into(), i32::from(command.ingress_port).into(),
            traffic_json.clone().into(),
            command.evidence_digest.clone().into(), backend.datetime_value(now),
            backend.datetime_value(command.expires_at)],
    )).await.map_err(store_error)?;
    if row.rows_affected() > 1 {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    let previous = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, actor_id, trace_id, correlation_id, plan_digest, traffic_command_json, ingress_port, evidence_digest, authorized_at, expires_at FROM module_static_native_ingress_authorizations
            WHERE rollout_id = {} AND publication_key = {}",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![backend.uuid_value(rollout), backend.uuid_value(key)],
        ))
        .await
        .map_err(store_error)?;
    if let Some(previous) = previous
        && previous
            .try_get::<String>("", "request_digest")
            .map_err(store_error)?
            == digest
        && previous
            .try_get::<String>("", "trace_id")
            .map_err(store_error)?
            == command.context.trace_id
        && uuid_from_row(&previous, "actor_id", backend).map_err(store_error)?
            == command.context.actor_id
        && uuid_from_row(&previous, "correlation_id", backend).map_err(store_error)?
            == command.context.correlation_id
        && previous
            .try_get::<String>("", "plan_digest")
            .map_err(store_error)?
            == command.expected_plan_digest
        && previous
            .try_get::<String>("", "traffic_command_json")
            .map_err(store_error)?
            == traffic_json
        && previous
            .try_get::<i32>("", "ingress_port")
            .map_err(store_error)?
            == i32::from(command.ingress_port)
        && previous
            .try_get::<String>("", "evidence_digest")
            .map_err(store_error)?
            == command.evidence_digest
    {
        let expiry = stored_native_deadline(
            command.expires_at,
            backend
                .datetime_from_row(&previous, "expires_at")
                .map_err(store_error)?,
        )?;
        let authorized_at = backend
            .datetime_from_row(&previous, "authorized_at")
            .map_err(store_error)?;
        if authorized_at >= expiry
            || expiry - authorized_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
                )
            || (row.rows_affected() == 1 && authorized_at != now)
        {
            return Err(ingress_denied());
        }
        return Ok(expiry);
    }
    Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
}
