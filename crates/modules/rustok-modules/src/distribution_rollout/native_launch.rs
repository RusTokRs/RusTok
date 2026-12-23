//! Operator-side successor authorization. Neither the stop journal nor this
//! inspection can be used by a native agent to claim worker or traffic work.
use super::native_drain::{
    load_launch_predecessor_receipt, load_native_drain_plan, load_stopped_recovery_drain_plan,
    lock_native_drain_heads, native_drain_assignments, native_drain_transaction,
};
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeLaunchPlan {
    pub launch_plan_digest: String,
    pub node_id: String,
    pub candidate: ModuleStaticDistributionRolloutWorkIdentity,
    pub candidate_artifact_digest: String,
    pub predecessor: ModuleStaticDistributionRolloutWorkIdentity,
    pub drain_receipt: ModuleStaticNativePredecessorDrainReceipt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeLaunchAuthorizationCommand {
    pub rollout_id: Uuid,
    pub node_id: String,
    pub expected_launch_plan_digest: String,
    pub signed_evidence_digest: String,
    pub expires_at: DateTime<Utc>,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeLaunchClaimCommand {
    pub rollout_id: Uuid,
    pub signed_evidence_digest: String,
    pub dispatch_key: Uuid,
    /// Supplied by the authenticated execution transport, not by the wire.
    pub node_id: String,
    pub actor_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeLaunchWorkItem {
    pub dispatch_key: Uuid,
    pub candidate: ModuleStaticDistributionRolloutWorkIdentity,
    pub candidate_artifact_digest: String,
    pub launch_plan_digest: String,
    pub signed_evidence_digest: String,
    pub drain_receipt: ModuleStaticNativePredecessorDrainReceipt,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl ModuleStaticNativeLaunchWorkItem {
    pub const MAX_DISPATCH_SECONDS: i64 = 15;

    pub fn remaining_window(&self) -> Option<std::time::Duration> {
        let remaining = (self.expires_at - self.issued_at).to_std().ok()?;
        (!remaining.is_zero()
            && remaining <= std::time::Duration::from_secs(Self::MAX_DISPATCH_SECONDS as u64))
        .then_some(remaining)
    }
}

/// Internal host-side acknowledgement of one exact executable boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleStaticNativeLaunchBootCommand {
    pub rollout_id: Uuid,
    pub node_id: String,
    pub dispatch_key: Uuid,
    pub signed_evidence_digest: String,
    pub process_id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativeLaunchBootReceipt {
    pub rollout_id: Uuid,
    pub node_id: String,
    pub dispatch_key: Uuid,
    pub signed_evidence_digest: String,
    pub artifact_digest: String,
    pub process_id: u32,
}

impl ModuleStaticNativeLaunchAuthorizationCommand {
    pub const MAX_LIFETIME_SECONDS: i64 = 300;
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    /// Obtain exact owner facts for the independent launch signer.
    pub async fn inspect_native_launch_plan(
        &self,
        rollout_id: Uuid,
        node_id: &str,
    ) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let plan = load_launch_plan(&tx, rollout_id, node_id).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Read the exact retained artifact and recorded exit after Recovery.
    /// This cannot issue executable work or grant workers or traffic.
    pub async fn inspect_native_recovery_launch_plan(
        &self,
        rollout_id: Uuid,
        node_id: &str,
    ) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
        let tx = native_drain_transaction(&self.db).await?;
        let plan = load_recovery_launch_plan(&tx, rollout_id, node_id).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Revalidate a stored decision for the exact independently verified
    /// evidence at the owner clock. This trusted host read, like inspection,
    /// does not issue executable work, a worker lease, or ingress authority.
    pub async fn verify_native_launch_decision(
        &self,
        rollout_id: Uuid,
        node_id: &str,
        signed_evidence_digest: &str,
    ) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
        if !valid_digest(signed_evidence_digest) {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        let plan = load_launch_plan(&tx, rollout_id, node_id).await?;
        let deny = || {
            ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "native launch has no current exact signed decision".into(),
            )
        };
        let decision = load_launch_decision(&tx, &plan, signed_evidence_digest)
            .await?
            .ok_or_else(deny)?;
        if decision.expires_at <= rollout_lease_database_now(&tx).await? {
            return Err(deny());
        }
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }

    /// Dispatch one exact, separately authorized launch to its executor.
    /// This does not claim the normal assignment or authorize worker/traffic
    /// admission. Retrying may recover a response, never extend the deadline.
    pub(super) async fn claim_authenticated_native_launch(
        &self,
        command: ModuleStaticNativeLaunchClaimCommand,
    ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.claim_launch(command, false).await
    }

    pub(super) async fn claim_authenticated_native_recovery_launch(
        &self,
        command: ModuleStaticNativeLaunchClaimCommand,
    ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.claim_launch(command, true).await
    }

    async fn claim_launch(
        &self,
        command: ModuleStaticNativeLaunchClaimCommand,
        recovery: bool,
    ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
    {
        if command.rollout_id.is_nil()
            || command.dispatch_key.is_nil()
            || command.actor_id.is_nil()
            || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
            || !valid_digest(&command.signed_evidence_digest)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        let plan = match if recovery {
            load_recovery_launch_plan(&tx, command.rollout_id, &command.node_id).await
        } else {
            load_launch_plan(&tx, command.rollout_id, &command.node_id).await
        } {
            Ok(plan) => plan,
            Err(
                ModuleStaticDistributionRolloutError::StaleRollout
                | ModuleStaticDistributionRolloutError::InvalidTransition
                | ModuleStaticDistributionRolloutError::InvalidTopology
                | ModuleStaticDistributionRolloutError::ClaimConflict,
            ) => {
                tx.commit().await.map_err(store_error)?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if recovery
            && !super::native_drain::is_recovery_stop_executor(
                &tx,
                command.rollout_id,
                plan.drain_receipt.idempotency_key,
                command.actor_id,
            )
            .await?
        {
            return Ok(None);
        }
        let Some(decision) =
            load_launch_decision(&tx, &plan, &command.signed_evidence_digest).await?
        else {
            tx.commit().await.map_err(store_error)?;
            return Ok(None);
        };
        let now = rollout_lease_database_now(&tx).await?;
        if decision.expires_at <= now {
            tx.commit().await.map_err(store_error)?;
            return Ok(None);
        }
        let expires_at = match decision.dispatch {
            Some(dispatch)
                if dispatch.key == command.dispatch_key
                    && dispatch.actor_id == command.actor_id
                    && dispatch.booted_pid.is_none()
                    && dispatch.expires_at > now
                    && dispatch.expires_at <= decision.expires_at =>
            {
                dispatch.expires_at
            }
            Some(_) => {
                tx.commit().await.map_err(store_error)?;
                return Ok(None);
            }
            None => {
                let expiry = now
                    .checked_add_signed(chrono::Duration::seconds(
                        ModuleStaticNativeLaunchWorkItem::MAX_DISPATCH_SECONDS,
                    ))
                    .ok_or(ModuleStaticDistributionRolloutError::LeaseOverflow)?
                    .min(decision.expires_at);
                persist_launch_dispatch(&tx, &command, expiry).await?;
                let stored = load_launch_decision(&tx, &plan, &command.signed_evidence_digest)
                    .await?
                    .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
                if stored.expires_at != decision.expires_at {
                    return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
                }
                stored
                    .dispatch
                    .filter(|dispatch| {
                        dispatch.key == command.dispatch_key
                            && dispatch.actor_id == command.actor_id
                            && dispatch.booted_pid.is_none()
                            && dispatch.expires_at == expiry
                    })
                    .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?
                    .expires_at
            }
        };
        let issued_at = now.max(rollout_lease_database_now(&tx).await?);
        if expires_at <= issued_at {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
        tx.commit().await.map_err(store_error)?;
        Ok(Some(ModuleStaticNativeLaunchWorkItem {
            dispatch_key: command.dispatch_key,
            candidate: plan.candidate,
            candidate_artifact_digest: plan.candidate_artifact_digest,
            launch_plan_digest: plan.launch_plan_digest,
            signed_evidence_digest: command.signed_evidence_digest,
            drain_receipt: plan.drain_receipt,
            issued_at,
            expires_at,
        }))
    }

    /// Record an independently verified successor decision. Default-deny
    /// host checks must bind the signature to the exact command and verify
    /// the operator. This prepares a future launch gate, not a worker or
    /// ingress lease, and does not advance assignment state.
    pub async fn authorize_native_launch(
        &self,
        command: ModuleStaticNativeLaunchAuthorizationCommand,
    ) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_launch(command, false).await
    }

    pub async fn authorize_native_recovery_launch(
        &self,
        command: ModuleStaticNativeLaunchAuthorizationCommand,
    ) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
        self.authorize_launch(command, true).await
    }

    async fn authorize_launch(
        &self,
        command: ModuleStaticNativeLaunchAuthorizationCommand,
        recovery: bool,
    ) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
        if command.rollout_id.is_nil()
            || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
            || !valid_digest(&command.expected_launch_plan_digest)
            || !valid_digest(&command.signed_evidence_digest)
            || command.context.tenant_id.is_some()
            || command.context.validate().is_err()
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = native_drain_transaction(&self.db).await?;
        let plan = if recovery {
            self.authorizer
                .authorize_native_recovery_launch_intent(&tx, &command)
                .await?;
            load_recovery_launch_plan(&tx, command.rollout_id, &command.node_id).await?
        } else {
            self.authorizer
                .authorize_native_launch_intent(&tx, &command)
                .await?;
            load_launch_plan(&tx, command.rollout_id, &command.node_id).await?
        };
        if plan.launch_plan_digest != command.expected_launch_plan_digest {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }

        let now = rollout_lease_database_now(&tx).await?;
        if command.expires_at <= now
            || command.expires_at - now
                > chrono::Duration::seconds(
                    ModuleStaticNativeLaunchAuthorizationCommand::MAX_LIFETIME_SECONDS,
                )
        {
            return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "native launch evidence is expired or outside its bounded window".into(),
            ));
        }
        let stored_deadline = persist_launch_authorization(&tx, &command).await?;
        if recovery {
            self.authorizer
                .authorize_native_recovery_launch_intent(&tx, &command)
                .await?;
        } else {
            self.authorizer
                .authorize_native_launch_intent(&tx, &command)
                .await?;
        }
        super::native_drain::ensure_native_authorization_live(
            &tx,
            stored_deadline,
            ModuleStaticNativeLaunchAuthorizationCommand::MAX_LIFETIME_SECONDS,
        )
        .await?;
        tx.commit().await.map_err(store_error)?;
        Ok(plan)
    }
}

/// Atomically bind the still-live owner dispatch to this verified local
/// process. The verifier runs against the locked owner plan in this same
/// transaction; it must check the independent signature and measured target.
/// This acknowledges boot only, not workers, traffic, readiness, or activation.
pub async fn record_native_launch_boot(
    db: &DatabaseConnection,
    command: ModuleStaticNativeLaunchBootCommand,
    verify: impl FnOnce(
        &ModuleStaticNativeLaunchPlan,
    ) -> Result<(), ModuleStaticDistributionRolloutError>,
) -> Result<ModuleStaticNativeLaunchBootReceipt, ModuleStaticDistributionRolloutError> {
    record_launch_boot(db, command, verify, false).await
}

/// Recovery boot is a distinct, paused acknowledgement. The Update worker
/// gate uses only its Update plan and cannot consume this receipt.
pub async fn record_native_recovery_launch_boot(
    db: &DatabaseConnection,
    command: ModuleStaticNativeLaunchBootCommand,
    verify: impl FnOnce(
        &ModuleStaticNativeLaunchPlan,
    ) -> Result<(), ModuleStaticDistributionRolloutError>,
) -> Result<ModuleStaticNativeLaunchBootReceipt, ModuleStaticDistributionRolloutError> {
    record_launch_boot(db, command, verify, true).await
}

async fn record_launch_boot(
    db: &DatabaseConnection,
    command: ModuleStaticNativeLaunchBootCommand,
    verify: impl FnOnce(
        &ModuleStaticNativeLaunchPlan,
    ) -> Result<(), ModuleStaticDistributionRolloutError>,
    recovery: bool,
) -> Result<ModuleStaticNativeLaunchBootReceipt, ModuleStaticDistributionRolloutError> {
    if command.rollout_id.is_nil()
        || command.dispatch_key.is_nil()
        || command.process_id == 0
        || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        || !valid_digest(&command.signed_evidence_digest)
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let tx = native_drain_transaction(db).await?;
    let plan = if recovery {
        load_recovery_launch_plan(&tx, command.rollout_id, &command.node_id).await?
    } else {
        load_launch_plan(&tx, command.rollout_id, &command.node_id).await?
    };
    let decision = load_launch_decision(&tx, &plan, &command.signed_evidence_digest)
        .await?
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    let dispatch = decision
        .dispatch
        .filter(|dispatch| dispatch.key == command.dispatch_key && dispatch.booted_pid.is_none())
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    verify(&plan)?;
    let now = rollout_lease_database_now(&tx).await?;
    if dispatch.expires_at <= now
        || decision.expires_at <= now
        || dispatch.expires_at > decision.expires_at
    {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let updated = tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("UPDATE module_static_native_launch_authorizations SET booted_pid = {}, booted_at = {}
            WHERE rollout_id = {} AND dispatch_key = {} AND booted_pid IS NULL",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4)),
        vec![
            i64::from(command.process_id).into(),
            backend.datetime_value(now),
            backend.uuid_value(command.rollout_id),
            backend.uuid_value(command.dispatch_key),
        ],
    )).await.map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    let stored = load_launch_decision(&tx, &plan, &command.signed_evidence_digest)
        .await?
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    if stored.expires_at != decision.expires_at
        || !stored.dispatch.is_some_and(|confirmed| {
            confirmed.key == dispatch.key
                && confirmed.actor_id == dispatch.actor_id
                && confirmed.expires_at == dispatch.expires_at
                && confirmed.booted_pid == Some(i64::from(command.process_id))
        })
    {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    ensure_rollout_lease_live(&tx, dispatch.expires_at.min(decision.expires_at)).await?;
    tx.commit().await.map_err(store_error)?;
    Ok(ModuleStaticNativeLaunchBootReceipt {
        rollout_id: command.rollout_id,
        node_id: command.node_id,
        dispatch_key: command.dispatch_key,
        signed_evidence_digest: command.signed_evidence_digest,
        process_id: command.process_id,
        artifact_digest: plan.candidate_artifact_digest,
    })
}

/// Reload the exact paused PID using the same current owner heads and drain
/// receipt as launch. Its consumed boot dispatch is not a worker deadline.
pub(super) async fn load_confirmed_native_boot(
    tx: &DatabaseTransaction,
    boot: &ModuleStaticNativeLaunchBootReceipt,
) -> Result<(ModuleStaticNativeLaunchPlan, Uuid, DateTime<Utc>), ModuleStaticDistributionRolloutError>
{
    validate_boot_receipt(boot)?;
    let plan = load_launch_plan(tx, boot.rollout_id, &boot.node_id).await?;
    resolve_confirmed_boot(tx, boot, plan).await
}

pub(super) async fn load_confirmed_native_recovery_boot(
    tx: &DatabaseTransaction,
    boot: &ModuleStaticNativeLaunchBootReceipt,
) -> Result<(ModuleStaticNativeLaunchPlan, Uuid, DateTime<Utc>), ModuleStaticDistributionRolloutError>
{
    validate_boot_receipt(boot)?;
    let plan = load_recovery_launch_plan(tx, boot.rollout_id, &boot.node_id).await?;
    resolve_confirmed_boot(tx, boot, plan).await
}

fn validate_boot_receipt(
    boot: &ModuleStaticNativeLaunchBootReceipt,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if boot.rollout_id.is_nil()
        || boot.dispatch_key.is_nil()
        || boot.process_id == 0
        || !valid_text(&boot.node_id, MAX_NODE_ID_BYTES)
        || !valid_digest(&boot.signed_evidence_digest)
        || !valid_digest(&boot.artifact_digest)
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

async fn resolve_confirmed_boot(
    tx: &DatabaseTransaction,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    plan: ModuleStaticNativeLaunchPlan,
) -> Result<(ModuleStaticNativeLaunchPlan, Uuid, DateTime<Utc>), ModuleStaticDistributionRolloutError>
{
    if plan.candidate_artifact_digest != boot.artifact_digest {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    let decision = load_launch_decision(tx, &plan, &boot.signed_evidence_digest)
        .await?
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    let dispatch = decision
        .dispatch
        .filter(|dispatch| {
            dispatch.key == boot.dispatch_key
                && dispatch.booted_pid == Some(i64::from(boot.process_id))
        })
        .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
    Ok((plan, dispatch.actor_id, decision.expires_at))
}

pub(super) async fn load_launch_plan(
    tx: &DatabaseTransaction,
    rollout_id: Uuid,
    node_id: &str,
) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
    let heads = lock_native_drain_heads(tx).await?;
    // The old process is already stopped. Its exact claim remains part of
    // evidence, but renewal or a currently live process is not required.
    let plan = load_native_drain_plan(tx, &heads, rollout_id, node_id, false).await?;
    launch_plan_from_drain(
        tx,
        plan,
        node_id,
        "rustok.static_distribution.native_launch",
    )
    .await
}

pub(super) async fn load_recovery_launch_plan(
    tx: &DatabaseTransaction,
    rollout_id: Uuid,
    node_id: &str,
) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
    let heads = lock_native_drain_heads(tx).await?;
    let plan = load_stopped_recovery_drain_plan(tx, &heads, rollout_id, node_id).await?;
    launch_plan_from_drain(
        tx,
        plan,
        node_id,
        "rustok.static_distribution.native_recovery_launch",
    )
    .await
}

async fn launch_plan_from_drain(
    tx: &DatabaseTransaction,
    plan: ModuleStaticNativeDrainPlan,
    node_id: &str,
    domain: &str,
) -> Result<ModuleStaticNativeLaunchPlan, ModuleStaticDistributionRolloutError> {
    let drain_receipt = load_launch_predecessor_receipt(tx, &plan, node_id).await?;
    let (next, _) = native_drain_assignments(&plan.candidate, &plan.predecessor, node_id)?;
    let launch_plan_digest =
        digest_json(&(domain, &plan.plan_digest, &drain_receipt)).map_err(promotion_error)?;
    Ok(ModuleStaticNativeLaunchPlan {
        launch_plan_digest,
        node_id: node_id.to_owned(),
        candidate: rollout_work_identity(&plan.candidate),
        candidate_artifact_digest: next.candidate_artifact_digest.clone(),
        predecessor: rollout_work_identity(&plan.predecessor),
        drain_receipt,
    })
}

pub(super) struct LaunchDecision {
    pub(super) signed_evidence_digest: String,
    pub(super) expires_at: DateTime<Utc>,
    pub(super) dispatch: Option<LaunchDispatch>,
}

pub(super) struct LaunchDispatch {
    pub(super) key: Uuid,
    pub(super) actor_id: Uuid,
    expires_at: DateTime<Utc>,
    pub(super) booted_pid: Option<i64>,
}

async fn load_launch_decision(
    tx: &DatabaseTransaction,
    plan: &ModuleStaticNativeLaunchPlan,
    signed_evidence_digest: &str,
) -> Result<Option<LaunchDecision>, ModuleStaticDistributionRolloutError> {
    Ok(load_current_launch_decision(tx, plan)
        .await?
        .filter(|decision| decision.signed_evidence_digest == signed_evidence_digest))
}

pub(super) async fn load_current_launch_decision(
    tx: &DatabaseTransaction,
    plan: &ModuleStaticNativeLaunchPlan,
) -> Result<Option<LaunchDecision>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT signed_evidence_digest, expires_at, dispatch_key, dispatch_actor_id, dispatch_expires_at, booted_pid
            FROM module_static_native_launch_authorizations WHERE rollout_id = {} AND node_id = {}
                AND launch_plan_digest = {}",
            backend.placeholder(1),
            backend.placeholder(2),
            backend.placeholder(3),
        ),
        vec![
            backend.uuid_value(plan.candidate.rollout_id),
            plan.node_id.clone().into(),
            plan.launch_plan_digest.clone().into(),
        ],
    ))
    .await
    .map_err(store_error)?
    .map(|row| {
        Ok(LaunchDecision {
            signed_evidence_digest: row.try_get("", "signed_evidence_digest").map_err(store_error)?,
            expires_at: backend
                .datetime_from_row(&row, "expires_at")
                .map_err(store_error)?,
            dispatch: match optional_uuid_from_row(&row, "dispatch_key", backend)? {
                None => None,
                Some(key) => Some(LaunchDispatch {
                    key,
                    actor_id: uuid_from_row(&row, "dispatch_actor_id", backend)
                        .map_err(store_error)?,
                    expires_at: backend
                        .datetime_from_row(&row, "dispatch_expires_at")
                        .map_err(store_error)?,
                    booted_pid: row.try_get("", "booted_pid").map_err(store_error)?,
                }),
            },
        })
    })
    .transpose()
}

async fn persist_launch_dispatch(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeLaunchClaimCommand,
    expiry: DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let updated = tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("UPDATE module_static_native_launch_authorizations SET dispatch_key = {},
            dispatch_actor_id = {}, dispatch_expires_at = {} WHERE rollout_id = {} AND dispatch_key IS NULL",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4)),
        vec![
            backend.uuid_value(command.dispatch_key),
            backend.uuid_value(command.actor_id),
            backend.datetime_value(expiry),
            backend.uuid_value(command.rollout_id),
        ],
    )).await.map_err(store_error)?;
    if updated.rows_affected() == 1 {
        Ok(())
    } else {
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }
}

async fn persist_launch_authorization(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativeLaunchAuthorizationCommand,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let digest = crate::idempotency::semantic_request_digest(command).map_err(promotion_error)?;
    let values = (1..=10)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let inserted = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_native_launch_authorizations (
            rollout_id, node_id, launch_plan_digest, signed_evidence_digest, request_digest,
            idempotency_key, actor_id, trace_id, correlation_id, expires_at, role
        ) VALUES ({values}, 'monolith') ON CONFLICT DO NOTHING"
            ),
            vec![
                backend.uuid_value(command.rollout_id),
                command.node_id.clone().into(),
                command.expected_launch_plan_digest.clone().into(),
                command.signed_evidence_digest.clone().into(),
                digest.clone().into(),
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
    if inserted.rows_affected() > 1 {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, trace_id, correlation_id, node_id, actor_id,
                launch_plan_digest, signed_evidence_digest, expires_at FROM module_static_native_launch_authorizations
            WHERE rollout_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                backend.uuid_value(command.rollout_id),
                backend.uuid_value(command.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if let Some(row) = existing {
        let recorded: String = row.try_get("", "request_digest").map_err(store_error)?;
        if recorded == digest
            && row.try_get::<String>("", "trace_id").map_err(store_error)?
                == command.context.trace_id
            && uuid_from_row(&row, "correlation_id", backend).map_err(store_error)?
                == command.context.correlation_id
            && row.try_get::<String>("", "node_id").map_err(store_error)? == command.node_id
            && uuid_from_row(&row, "actor_id", backend).map_err(store_error)?
                == command.context.actor_id
        {
            if row
                .try_get::<String>("", "launch_plan_digest")
                .map_err(store_error)?
                != command.expected_launch_plan_digest
                || row
                    .try_get::<String>("", "signed_evidence_digest")
                    .map_err(store_error)?
                    != command.signed_evidence_digest
            {
                return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
            }
            return super::native_drain::stored_native_deadline(
                command.expires_at,
                backend
                    .datetime_from_row(&row, "expires_at")
                    .map_err(store_error)?,
            );
        }
    }
    Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
}
