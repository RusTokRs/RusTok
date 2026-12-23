//! Worker authority belongs to Modules; committing it does not start workers
//! or change assignments, readiness, ingress or the observed release.
use super::native_drain::{
    ensure_native_authorization_live, native_drain_transaction, stored_native_deadline,
};
use super::native_launch::{
    load_confirmed_native_boot, load_confirmed_native_recovery_boot, load_current_launch_decision,
    load_launch_plan, load_recovery_launch_plan,
};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeWorkerPlan {
    pub plan_digest: String,
    pub launch: ModuleStaticNativeLaunchPlan,
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub executor_actor_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeWorkerAuthorizationCommand {
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub expected_plan_digest: String,
    pub worker_evidence_digest: String,
    pub expires_at: DateTime<Utc>,
    pub context: ModuleCommandContext,
}

impl ModuleStaticNativeWorkerAuthorizationCommand {
    pub const MAX_LIFETIME_SECONDS: i64 = 30;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeWorkerConsumeCommand {
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub admission_key: Uuid,
    pub worker_evidence_digest: String,
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    /// Read exact owner facts for separately authorizing workers.
    pub async fn inspect_native_worker_plan(
        &self,
        boot: &ModuleStaticNativeLaunchBootReceipt,
    ) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
        self.inspect_worker_plan(boot, false).await
    }

    pub async fn inspect_native_recovery_worker_plan(
        &self,
        boot: &ModuleStaticNativeLaunchBootReceipt,
    ) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
        self.inspect_worker_plan(boot, true).await
    }

    async fn inspect_worker_plan(
        &self,
        boot: &ModuleStaticNativeLaunchBootReceipt,
        recovery: bool,
    ) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let (plan, launch_expiry) = load_worker_plan(&tx, boot, recovery).await?;
        if rollout_lease_database_now(&tx).await? >= launch_expiry {
            return Err(worker_admission_denied());
        }
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Resolve the current confirmed PID for the independent worker signer;
    /// no delivery, admission or assignment state is changed by this read.
    pub async fn inspect_current_native_worker_plan(
        &self,
        rollout_id: Uuid,
        node_id: &str,
    ) -> Result<(ModuleStaticNativeWorkerPlan, DateTime<Utc>), ModuleStaticDistributionRolloutError>
    {
        self.inspect_current_worker_plan(rollout_id, node_id, false)
            .await
    }

    pub async fn inspect_current_native_recovery_worker_plan(
        &self,
        rollout_id: Uuid,
        node_id: &str,
    ) -> Result<(ModuleStaticNativeWorkerPlan, DateTime<Utc>), ModuleStaticDistributionRolloutError>
    {
        self.inspect_current_worker_plan(rollout_id, node_id, true)
            .await
    }

    async fn inspect_current_worker_plan(
        &self,
        rollout_id: Uuid,
        node_id: &str,
        recovery: bool,
    ) -> Result<(ModuleStaticNativeWorkerPlan, DateTime<Utc>), ModuleStaticDistributionRolloutError>
    {
        let tx = native_drain_transaction(&self.db).await?;
        let launch = if recovery {
            load_recovery_launch_plan(&tx, rollout_id, node_id).await?
        } else {
            load_launch_plan(&tx, rollout_id, node_id).await?
        };
        let decision = load_current_launch_decision(&tx, &launch)
            .await?
            .ok_or_else(worker_admission_denied)?;
        let dispatch = decision.dispatch.ok_or_else(worker_admission_denied)?;
        let process_id = dispatch
            .booted_pid
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid != 0)
            .ok_or_else(worker_admission_denied)?;
        if decision.expires_at <= rollout_lease_database_now(&tx).await? {
            return Err(worker_admission_denied());
        }
        let boot = ModuleStaticNativeLaunchBootReceipt {
            rollout_id,
            node_id: node_id.to_owned(),
            dispatch_key: dispatch.key,
            signed_evidence_digest: decision.signed_evidence_digest,
            artifact_digest: launch.candidate_artifact_digest.clone(),
            process_id,
        };
        let plan = worker_plan(launch, &boot, dispatch.actor_id, recovery)?;
        tx.commit().await.map_err(store_error)?;
        Ok((plan, decision.expires_at))
    }

    /// Persist one separate decision under the owner locks. Repeating exactly
    /// the same request does not replace its key or extend its deadline.
    pub async fn authorize_native_workers(
        &self,
        command: ModuleStaticNativeWorkerAuthorizationCommand,
    ) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_workers(command, false).await
    }

    pub async fn authorize_native_recovery_workers(
        &self,
        command: ModuleStaticNativeWorkerAuthorizationCommand,
    ) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_workers(command, true).await
    }

    async fn authorize_workers(
        &self,
        command: ModuleStaticNativeWorkerAuthorizationCommand,
        recovery: bool,
    ) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
        if !valid_digest(&command.expected_plan_digest)
            || !valid_worker_evidence(&command.boot, &command.worker_evidence_digest)
            || command.context.tenant_id.is_some()
            || command.context.validate().is_err()
            || command.context.idempotency_key == command.boot.dispatch_key
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        // Same ordering as launch: the host authorizer validates authority
        // within this transaction before acquiring rollout owner locks.
        if recovery {
            self.authorizer
                .authorize_native_recovery_worker_intent(&tx, &command)
                .await?;
        } else {
            self.authorizer
                .authorize_native_worker_intent(&tx, &command)
                .await?;
        }
        let (plan, launch_expiry) = load_worker_plan(&tx, &command.boot, recovery).await?;
        if plan.plan_digest != command.expected_plan_digest {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        let now = rollout_lease_database_now(&tx).await?;
        if command.expires_at <= now
            || command.expires_at > launch_expiry
            || command.expires_at - now
                > chrono::Duration::seconds(
                    ModuleStaticNativeWorkerAuthorizationCommand::MAX_LIFETIME_SECONDS,
                )
        {
            return Err(worker_admission_denied());
        }
        let stored_expiry = persist_worker_admission(&tx, &command, now).await?;
        if recovery {
            self.authorizer
                .authorize_native_recovery_worker_intent(&tx, &command)
                .await?;
        } else {
            self.authorizer
                .authorize_native_worker_intent(&tx, &command)
                .await?;
        }
        let (current, current_launch_expiry) =
            load_worker_plan(&tx, &command.boot, recovery).await?;
        if current != plan || stored_expiry > current_launch_expiry {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        ensure_native_authorization_live(
            &tx,
            stored_expiry,
            ModuleStaticNativeWorkerAuthorizationCommand::MAX_LIFETIME_SECONDS,
        )
        .await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }
}

/// Trusted in-process host boundary. The verifier must match the live local
/// PID, signed evidence and connected target to the locked plan; this port
/// must not be exposed to ordinary assignment clients. A consumed key can't
/// grant a second worker start, even if its response was lost.
pub async fn consume_native_worker_admission(
    db: &DatabaseConnection,
    command: ModuleStaticNativeWorkerConsumeCommand,
    verify: impl FnOnce(
        &ModuleStaticNativeWorkerPlan,
    ) -> Result<(), ModuleStaticDistributionRolloutError>,
) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
    consume_worker_admission(db, command, verify, false).await
}

/// Trusted Recovery host boundary. An Update grant cannot admit workers here.
pub async fn consume_native_recovery_worker_admission(
    db: &DatabaseConnection,
    command: ModuleStaticNativeWorkerConsumeCommand,
    verify: impl FnOnce(
        &ModuleStaticNativeWorkerPlan,
    ) -> Result<(), ModuleStaticDistributionRolloutError>,
) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
    consume_worker_admission(db, command, verify, true).await
}

async fn consume_worker_admission(
    db: &DatabaseConnection,
    command: ModuleStaticNativeWorkerConsumeCommand,
    verify: impl FnOnce(
        &ModuleStaticNativeWorkerPlan,
    ) -> Result<(), ModuleStaticDistributionRolloutError>,
    recovery: bool,
) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
    if command.admission_key.is_nil()
        || command.admission_key == command.boot.dispatch_key
        || !valid_worker_evidence(&command.boot, &command.worker_evidence_digest)
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let tx = native_drain_transaction(db).await?;
    let (plan, launch_expiry) = load_worker_plan(&tx, &command.boot, recovery).await?;
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let handle = vec![
        backend.uuid_value(command.boot.rollout_id),
        plan.plan_digest.clone().into(),
        command.worker_evidence_digest.into(),
        backend.uuid_value(command.admission_key),
    ];
    let scope = format!(
        "rollout_id = {} AND plan_digest = {} AND evidence_digest = {}
         AND admission_key = {}",
        backend.placeholder(1),
        backend.placeholder(2),
        backend.placeholder(3),
        backend.placeholder(4)
    );
    let pending = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT authorized_at, expires_at FROM module_static_native_worker_admissions WHERE {scope} AND consumed_at IS NULL"),
            handle.clone(),
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(worker_admission_denied)?;
    let expires_at = backend
        .datetime_from_row(&pending, "expires_at")
        .map_err(store_error)?;
    let authorized_at = backend
        .datetime_from_row(&pending, "authorized_at")
        .map_err(store_error)?;
    let checked_at = rollout_lease_database_now(&tx).await?;
    if !worker_admission_bounds(authorized_at, expires_at, launch_expiry)
        || authorized_at > checked_at
        || expires_at <= checked_at
    {
        return Err(worker_admission_denied());
    }
    verify(&plan)?;
    let now = rollout_lease_database_now(&tx).await?;
    if expires_at <= now || now < authorized_at {
        return Err(worker_admission_denied());
    }
    let mut values = handle.clone();
    values.push(backend.datetime_value(now));
    let updated = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_native_worker_admissions SET consumed_at = {} WHERE {scope} AND consumed_at IS NULL",
                backend.placeholder(5)
            ),
            values,
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(worker_admission_denied());
    }
    let receipt = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT authorized_at, expires_at, consumed_at FROM module_static_native_worker_admissions WHERE {scope} AND consumed_at IS NOT NULL"),
        handle,
    )).await.map_err(store_error)?.ok_or_else(worker_admission_denied)?;
    if backend
        .datetime_from_row(&receipt, "authorized_at")
        .map_err(store_error)?
        != authorized_at
        || backend
            .datetime_from_row(&receipt, "expires_at")
            .map_err(store_error)?
            != expires_at
        || backend
            .datetime_from_row(&receipt, "consumed_at")
            .map_err(store_error)?
            != now
    {
        return Err(worker_admission_denied());
    }
    let (current, current_launch_expiry) = load_worker_plan(&tx, &command.boot, recovery).await?;
    if current != plan || expires_at > current_launch_expiry {
        return Err(ModuleStaticDistributionRolloutError::StaleRollout);
    }
    ensure_native_authorization_live(
        &tx,
        expires_at,
        ModuleStaticNativeWorkerAuthorizationCommand::MAX_LIFETIME_SECONDS,
    )
    .await?;
    tx.commit().await.map_err(store_error)?;
    Ok(plan)
}

fn worker_admission_bounds(
    authorized_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    launch_expiry: DateTime<Utc>,
) -> bool {
    authorized_at < expires_at
        && expires_at <= launch_expiry
        && expires_at - authorized_at
            <= chrono::Duration::seconds(
                ModuleStaticNativeWorkerAuthorizationCommand::MAX_LIFETIME_SECONDS,
            )
}

fn valid_worker_evidence(boot: &ModuleStaticNativeLaunchBootReceipt, digest: &str) -> bool {
    valid_digest(digest) && digest != boot.signed_evidence_digest
}

fn worker_admission_denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native worker admission is missing, expired or already consumed".into(),
    )
}

pub(super) async fn load_consumed_native_worker(
    tx: &DatabaseTransaction,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    admission_key: Uuid,
    recovery: bool,
) -> Result<
    (ModuleStaticNativeWorkerPlan, DateTime<Utc>, DateTime<Utc>),
    ModuleStaticDistributionRolloutError,
> {
    let (plan, launch_expiry) = load_worker_plan(tx, boot, recovery).await?;
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let receipt = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT authorized_at, expires_at, consumed_at FROM module_static_native_worker_admissions
            WHERE rollout_id = {} AND plan_digest = {} AND admission_key = {}
                AND consumed_at IS NOT NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3)
            ),
            vec![
                backend.uuid_value(boot.rollout_id),
                plan.plan_digest.clone().into(),
                backend.uuid_value(admission_key),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(worker_admission_denied)?;
    let consumed_at = backend
        .datetime_from_row(&receipt, "consumed_at")
        .map_err(store_error)?;
    let authorized_at = backend
        .datetime_from_row(&receipt, "authorized_at")
        .map_err(store_error)?;
    let expires_at = backend
        .datetime_from_row(&receipt, "expires_at")
        .map_err(store_error)?;
    if !worker_admission_bounds(authorized_at, expires_at, launch_expiry)
        || consumed_at < authorized_at
        || consumed_at >= expires_at
        || consumed_at > rollout_lease_database_now(tx).await?
    {
        return Err(worker_admission_denied());
    }
    Ok((plan, launch_expiry, consumed_at))
}

async fn load_worker_plan(
    tx: &DatabaseTransaction,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    recovery: bool,
) -> Result<(ModuleStaticNativeWorkerPlan, DateTime<Utc>), ModuleStaticDistributionRolloutError> {
    let (launch, executor_actor_id, launch_expiry) = if recovery {
        load_confirmed_native_recovery_boot(tx, boot).await?
    } else {
        load_confirmed_native_boot(tx, boot).await?
    };
    Ok((
        worker_plan(launch, boot, executor_actor_id, recovery)?,
        launch_expiry,
    ))
}

fn worker_plan(
    launch: ModuleStaticNativeLaunchPlan,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    executor_actor_id: Uuid,
    recovery: bool,
) -> Result<ModuleStaticNativeWorkerPlan, ModuleStaticDistributionRolloutError> {
    let plan_digest = digest_json(&(
        if recovery {
            "rustok.static_distribution.native_recovery_workers"
        } else {
            "rustok.static_distribution.native_workers"
        },
        &launch.launch_plan_digest,
        boot,
        executor_actor_id,
    ))
    .map_err(promotion_error)?;
    Ok(ModuleStaticNativeWorkerPlan {
        plan_digest,
        launch,
        boot: boot.clone(),
        executor_actor_id,
    })
}

async fn persist_worker_admission(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeWorkerAuthorizationCommand,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let digest = crate::idempotency::semantic_request_digest(command).map_err(promotion_error)?;
    let values = (1..=10)
        .map(|i| backend.placeholder(i))
        .collect::<Vec<_>>()
        .join(", ");
    let inserted = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_native_worker_admissions (
            rollout_id, plan_digest, evidence_digest, request_digest, admission_key,
            actor_id, trace_id, correlation_id, authorized_at, expires_at
        ) VALUES ({values}) ON CONFLICT DO NOTHING"
            ),
            vec![
                backend.uuid_value(command.boot.rollout_id),
                command.expected_plan_digest.clone().into(),
                command.worker_evidence_digest.clone().into(),
                digest.clone().into(),
                backend.uuid_value(command.context.idempotency_key),
                backend.uuid_value(command.context.actor_id),
                command.context.trace_id.clone().into(),
                backend.uuid_value(command.context.correlation_id),
                backend.datetime_value(now),
                backend.datetime_value(crate::backend::align_to_storage_precision(
                    command.expires_at,
                )),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() > 1 {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, actor_id, trace_id, correlation_id, plan_digest, evidence_digest, authorized_at, expires_at FROM module_static_native_worker_admissions
            WHERE rollout_id = {} AND admission_key = {}",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                backend.uuid_value(command.boot.rollout_id),
                backend.uuid_value(command.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if let Some(row) = existing
        && row
            .try_get::<String>("", "request_digest")
            .map_err(store_error)?
            == digest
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
            .try_get::<String>("", "evidence_digest")
            .map_err(store_error)?
            == command.worker_evidence_digest
    {
        let expiry = stored_native_deadline(
            command.expires_at,
            backend
                .datetime_from_row(&row, "expires_at")
                .map_err(store_error)?,
        )?;
        let authorized_at = backend
            .datetime_from_row(&row, "authorized_at")
            .map_err(store_error)?;
        if !worker_admission_bounds(authorized_at, expiry, command.expires_at)
            || (inserted.rows_affected() == 1 && authorized_at != now)
        {
            return Err(worker_admission_denied());
        }
        return Ok(expiry);
    }
    Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
}
