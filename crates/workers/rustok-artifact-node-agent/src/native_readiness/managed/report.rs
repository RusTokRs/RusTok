//! Send local clean-exit evidence to the owner using a drain-only certificate.

use rustok_artifact_node_transport::proto::{
    ClaimPredecessorDrainRequest, RecordPredecessorDrainRequest, RecordRecoveryDrainRequest,
    claim_predecessor_drain_response,
};
use rustok_modules::{
    ModuleCommandContext, ModuleReconciliationPhase, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionRole, ModuleStaticDistributionRollout,
    ModuleStaticDistributionRolloutStatus, ModuleStaticDistributionTransitionKind,
    ModuleStaticNativeDrainWorkItem, ModuleStaticNativeLaunchBootReceipt,
    ModuleStaticNativePredecessorDrainReceipt, ModuleStaticNativeRecoveryDrainWorkItem,
    ModuleStaticNativeRecoveryExit,
};
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};
use tonic::transport::{ClientTlsConfig, Endpoint};
use uuid::Uuid;

use super::ManagedNativeExit;
use crate::native_lease::{
    NativeClient, REVISION, RPC_TIMEOUT, connect, rpc_error, validate_protocol,
};

/// Request IDs must be retained verbatim when retrying an uncertain write.
pub struct NativeDrainRecordContext {
    pub expected_rollout_state_revision: u64,
    pub idempotency_key: Uuid,
    pub trace_id: String,
    pub correlation_id: Uuid,
}

pub struct NativeDrainReporter {
    controller: NativeClient,
    node_id: Uuid,
}

/// Exact short dispatch received over the independently authenticated
/// owner transport. Its deadline governs beginning the stop, not reporting
/// verified exit later; the latter can be retried with the same key.
pub struct NativePlannedDrain {
    reporter: NativeDrainReporter,
    work: ModuleStaticNativeDrainWorkItem,
    deadline: Instant,
}

impl NativePlannedDrain {
    fn context(&self) -> NativeDrainRecordContext {
        NativeDrainRecordContext {
            expected_rollout_state_revision: self.work.rollout_state_revision,
            idempotency_key: self.work.dispatch_key,
            trace_id: self.work.trace_id.clone(),
            correlation_id: self.work.correlation_id,
        }
    }

    pub(super) fn validate_against(
        &self,
        active: &ModuleStaticDistributionAssignmentWorkItem,
    ) -> Result<(), String> {
        if Instant::now() >= self.deadline {
            return Err("planned native drain dispatch expired".into());
        }
        validate_plan_against(
            &self.work.candidate,
            &self.work.predecessor,
            self.reporter.node_id,
            &self.context(),
            active,
        )
    }

    /// Revalidate with the owner immediately before withdrawing ingress.
    /// Retransmission cannot extend the original local deadline.
    pub(super) async fn revalidate(&mut self) -> Result<(), String> {
        let (current, deadline) = self
            .reporter
            .claim_dispatch(self.work.predecessor.rollout_id, self.work.dispatch_key)
            .await?
            .ok_or("owner no longer authorizes the planned native drain")?;
        if current.dispatch_key != self.work.dispatch_key
            || current.rollout_state_revision != self.work.rollout_state_revision
            || current.candidate != self.work.candidate
            || current.predecessor != self.work.predecessor
            || current.expires_at != self.work.expires_at
            || current.trace_id != self.work.trace_id
            || current.correlation_id != self.work.correlation_id
        {
            return Err("native drain dispatch identity changed during revalidation".into());
        }
        self.deadline = self.deadline.min(deadline);
        if Instant::now() >= self.deadline {
            return Err("planned native drain dispatch expired".into());
        }
        Ok(())
    }

    pub(super) fn is_live(&self) -> bool {
        Instant::now() < self.deadline
    }

    pub(super) fn stop_deadline(&self) -> Instant {
        self.deadline
    }

    /// Retry only this exact write with the same exit and dispatch key.
    /// A receipt must never be interpreted as authority to start a successor.
    pub async fn record_exit(
        &mut self,
        exit: &ManagedNativeExit,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, String> {
        let context = self.context();
        self.reporter
            .record_exit(exit, &self.work.candidate, &self.work.predecessor, &context)
            .await
    }
}

impl NativeDrainReporter {
    pub async fn connect(
        endpoint: Endpoint,
        tls: ClientTlsConfig,
        node_id: Uuid,
    ) -> Result<Self, String> {
        if node_id.is_nil() {
            return Err("native drain reporter requires a non-nil node ID".into());
        }
        Ok(Self {
            controller: connect(endpoint, tls).await?,
            node_id,
        })
    }

    async fn claim_dispatch(
        &mut self,
        predecessor_rollout_id: Uuid,
        dispatch_key: Uuid,
    ) -> Result<Option<(ModuleStaticNativeDrainWorkItem, Instant)>, String> {
        let sent = Instant::now();
        let response = timeout(
            RPC_TIMEOUT,
            self.controller
                .claim_predecessor_drain(ClaimPredecessorDrainRequest {
                    protocol_revision: REVISION,
                    predecessor_rollout_id: predecessor_rollout_id.to_string(),
                    dispatch_key: dispatch_key.to_string(),
                }),
        )
        .await
        .map_err(|_| "native drain claim timed out".to_string())?
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        let item = match response.result {
            Some(claim_predecessor_drain_response::Result::WorkItemJson(bytes)) => {
                serde_json::from_slice::<ModuleStaticNativeDrainWorkItem>(&bytes)
                    .map_err(|_| "invalid native drain work".to_string())?
            }
            Some(claim_predecessor_drain_response::Result::NoAssignment(_)) => return Ok(None),
            None => return Err("native drain claim omitted its result".into()),
        };
        if item.dispatch_key != dispatch_key
            || item.predecessor.rollout_id != predecessor_rollout_id
        {
            return Err("native drain claim names a different operation".into());
        }
        let context = NativeDrainRecordContext {
            expected_rollout_state_revision: item.rollout_state_revision,
            idempotency_key: item.dispatch_key,
            trace_id: item.trace_id.clone(),
            correlation_id: item.correlation_id,
        };
        validate_snapshots(&item.candidate, &item.predecessor, self.node_id, &context)?;
        let deadline = drain_dispatch_deadline(sent, Instant::now(), &item)
            .ok_or("native drain dispatch has no usable time remaining")?;
        Ok(Some((item, deadline)))
    }

    /// One supervisor instance retains one dispatch key across all polls.
    /// Absence or an unavailable owner does not stop the retained process.
    pub async fn wait_for_dispatch(
        mut self,
        predecessor_rollout_id: Uuid,
        poll_interval: Duration,
    ) -> NativePlannedDrain {
        let dispatch_key = Uuid::new_v4();
        loop {
            match self
                .claim_dispatch(predecessor_rollout_id, dispatch_key)
                .await
            {
                Ok(Some((work, deadline))) => {
                    return NativePlannedDrain {
                        reporter: self,
                        work,
                        deadline,
                    };
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "native planned stop was not dispatched"),
            }
            sleep(poll_interval.max(Duration::from_millis(250))).await;
        }
    }

    /// Report only after the local guard observed clean exit. Both snapshots
    /// must come from the rollout owner. A receipt is not admission to serve.
    pub async fn record_exit(
        &mut self,
        exit: &ManagedNativeExit,
        candidate: &ModuleStaticDistributionRollout,
        predecessor: &ModuleStaticDistributionRollout,
        context: &NativeDrainRecordContext,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, String> {
        let request = request_for_exit(exit, candidate, predecessor, self.node_id, context)?;
        let response = timeout(
            RPC_TIMEOUT,
            self.controller.record_predecessor_drain(request),
        )
        .await
        .map_err(|_| "native drain record timed out; retry the same request".to_string())?
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        let receipt: ModuleStaticNativePredecessorDrainReceipt =
            serde_json::from_slice(&response.receipt_json)
                .map_err(|_| "invalid native drain receipt".to_string())?;
        validate_receipt(
            &receipt,
            candidate.rollout_id,
            predecessor.rollout_id,
            self.node_id,
            context.idempotency_key,
        )?;
        Ok(receipt)
    }
}

/// Uses the execution certificate of the incumbent supervisor, never the
/// Update drain credential. Claiming a plan cannot stop the process.
pub struct NativeRecoveryDrainClient {
    controller: NativeClient,
}

pub struct NativeRecoveryDrainPlan {
    work: ModuleStaticNativeRecoveryDrainWorkItem,
    deadline: Instant,
}

impl NativeRecoveryDrainClient {
    pub(super) fn from_authenticated(controller: NativeClient) -> Self {
        Self { controller }
    }

    pub async fn connect(endpoint: Endpoint, tls: ClientTlsConfig) -> Result<Self, String> {
        Ok(Self {
            controller: connect(endpoint, tls).await?,
        })
    }

    pub(super) async fn claim(
        &mut self,
        boot: &ModuleStaticNativeLaunchBootReceipt,
        dispatch_key: Uuid,
    ) -> Result<Option<NativeRecoveryDrainPlan>, String> {
        if dispatch_key.is_nil() || boot.rollout_id.is_nil() || boot.process_id == 0 {
            return Err("recovery drain requires the owned boot and dispatch key".into());
        }
        let sent = Instant::now();
        let response = timeout(
            RPC_TIMEOUT,
            self.controller
                .claim_recovery_drain(ClaimPredecessorDrainRequest {
                    protocol_revision: REVISION,
                    predecessor_rollout_id: boot.rollout_id.to_string(),
                    dispatch_key: dispatch_key.to_string(),
                }),
        )
        .await
        .map_err(|_| "native recovery drain claim timed out".to_string())?
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        let work: ModuleStaticNativeRecoveryDrainWorkItem = match response.result {
            Some(claim_predecessor_drain_response::Result::WorkItemJson(bytes)) => {
                serde_json::from_slice(&bytes)
                    .map_err(|_| "invalid native recovery drain work".to_string())?
            }
            Some(claim_predecessor_drain_response::Result::NoAssignment(_)) => return Ok(None),
            None => return Err("native recovery drain claim omitted its result".into()),
        };
        validate_recovery_drain_work(&work, boot, dispatch_key)?;
        let deadline = drain_dispatch_deadline(sent, Instant::now(), &work.work)
            .ok_or("native recovery drain has no usable time remaining")?;
        Ok(Some(NativeRecoveryDrainPlan { work, deadline }))
    }
    /// Report only the persisted local evidence, retrying the exact bytes
    /// after transient transport failures. A definite denial retains the fence.
    pub(super) async fn record_exit(
        &mut self,
        exit: &ModuleStaticNativeRecoveryExit,
    ) -> Result<(), String> {
        let request = RecordRecoveryDrainRequest {
            protocol_revision: REVISION,
            exit_json: serde_json::to_vec(exit)
                .map_err(|_| "could not encode native Recovery exit")?,
        };
        for attempt in 0..3 {
            let response = match timeout(
                RPC_TIMEOUT,
                self.controller.record_recovery_drain(request.clone()),
            )
            .await
            {
                Ok(Ok(response)) => response.into_inner(),
                Ok(Err(error))
                    if matches!(
                        error.code(),
                        tonic::Code::Unavailable | tonic::Code::DeadlineExceeded
                    ) && attempt < 2 =>
                {
                    continue;
                }
                Ok(Err(error)) => return Err(rpc_error(error)),
                Err(_) if attempt < 2 => continue,
                Err(_) => {
                    return Err(
                        "native Recovery exit acknowledgement timed out; fence retained".into(),
                    );
                }
            };
            validate_protocol(response.protocol_revision)?;
            let receipt = serde_json::from_slice(&response.receipt_json)
                .map_err(|_| "invalid native Recovery exit acknowledgement".to_string())?;
            let node_id =
                Uuid::parse_str(&exit.incumbent.node_id).map_err(|_| "invalid Recovery node")?;
            return validate_receipt(
                &receipt,
                exit.recovery_rollout_id,
                exit.incumbent.rollout_id,
                node_id,
                exit.recovery_dispatch_key,
            );
        }
        Err("native Recovery exit was not acknowledged; fence retained".into())
    }
}

impl NativeRecoveryDrainPlan {
    pub(super) fn into_exit(
        self,
        incumbent: ModuleStaticNativeLaunchBootReceipt,
    ) -> ModuleStaticNativeRecoveryExit {
        let work = self.work.work;
        ModuleStaticNativeRecoveryExit {
            incumbent,
            recovery_rollout_id: work.candidate.rollout_id,
            recovery_dispatch_key: work.dispatch_key,
            retained_artifact_digest: work.candidate.assignments[0]
                .candidate_artifact_digest
                .clone(),
            rollout_state_revision: work.rollout_state_revision,
            candidate_observation_revision: work.candidate.assignments[0].observation_revision,
            predecessor_observation_revision: work.predecessor.assignments[0].observation_revision,
            trace_id: work.trace_id,
            correlation_id: work.correlation_id,
        }
    }

    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    pub(super) fn is_live(&self) -> bool {
        Instant::now() < self.deadline
    }

    /// Re-read owner authority with the original key and keep the earlier
    /// local deadline. This does not revalidate the migration journal or
    /// authorize a local stop.
    pub(super) async fn revalidate(
        &mut self,
        client: &mut NativeRecoveryDrainClient,
        boot: &ModuleStaticNativeLaunchBootReceipt,
    ) -> Result<(), String> {
        let current = client
            .claim(boot, self.work.work.dispatch_key)
            .await?
            .ok_or("owner no longer authorizes the recovery drain")?;
        self.accept_revalidation(current)
    }

    fn accept_revalidation(&mut self, mut current: Self) -> Result<(), String> {
        // The database sets issued_at to the time of each reply, not a new grant.
        current.work.work.issued_at = self.work.work.issued_at;
        if current.work != self.work {
            return Err("native recovery drain changed during revalidation".into());
        }
        self.deadline = self.deadline.min(current.deadline);
        if Instant::now() >= self.deadline {
            return Err("native recovery drain dispatch expired".into());
        }
        Ok(())
    }
}

fn validate_recovery_drain_work(
    recovery: &ModuleStaticNativeRecoveryDrainWorkItem,
    boot: &ModuleStaticNativeLaunchBootReceipt,
    dispatch_key: Uuid,
) -> Result<(), String> {
    let work = &recovery.work;
    let ([candidate], [incumbent]) = (
        work.candidate.assignments.as_slice(),
        work.predecessor.assignments.as_slice(),
    ) else {
        return Err("native recovery drain is not a monolith".into());
    };
    if recovery.predecessor_pid != boot.process_id
        || boot.process_id == 0
        || dispatch_key.is_nil()
        || work.dispatch_key != dispatch_key
        || work.rollout_state_revision == 0
        || work.predecessor.rollout_id != boot.rollout_id
        || work.candidate.rollout_id.is_nil()
        || work.candidate.rollout_id == boot.rollout_id
        || work.candidate.predecessor_rollout_id != Some(boot.rollout_id)
        || work.candidate.transition_kind != ModuleStaticDistributionTransitionKind::Recovery
        || work.candidate.status != ModuleStaticDistributionRolloutStatus::Preparing
        || work.predecessor.status != ModuleStaticDistributionRolloutStatus::Converged
        || candidate.node_id != boot.node_id
        || incumbent.node_id != boot.node_id
        || candidate.role != ModuleStaticDistributionRole::Monolith
        || incumbent.role != ModuleStaticDistributionRole::Monolith
        || candidate.phase != ModuleReconciliationPhase::Prepared
        || incumbent.phase != ModuleReconciliationPhase::Active
        || incumbent.candidate_artifact_digest != boot.artifact_digest
        || incumbent.predecessor_artifact_digest.as_deref()
            != Some(candidate.candidate_artifact_digest.as_str())
        || work.predecessor.rollout_revision.checked_add(1) != Some(work.candidate.rollout_revision)
    {
        return Err("native recovery drain does not match the owned serving process".into());
    }
    Ok(())
}

fn drain_dispatch_deadline(
    sent: Instant,
    received: Instant,
    item: &ModuleStaticNativeDrainWorkItem,
) -> Option<Instant> {
    // Charge the entire round trip and a safety margin. Do not compare the
    // local wall clock with the database clock.
    item.remaining_window()
        .and_then(|window| window.checked_sub(Duration::from_millis(500)))
        .and_then(|budget| sent.checked_add(budget))
        .filter(|deadline| *deadline > received)
}

fn request_for_exit(
    exit: &ManagedNativeExit,
    candidate: &ModuleStaticDistributionRollout,
    predecessor: &ModuleStaticDistributionRollout,
    node_id: Uuid,
    context: &NativeDrainRecordContext,
) -> Result<RecordPredecessorDrainRequest, String> {
    let (next, old) = validate_snapshots(candidate, predecessor, node_id, context)?;
    if exit.operation_id != predecessor.rollout_id
        || exit.role != old.role.as_str()
        || exit.artifact_digest() != old.candidate_artifact_digest
    {
        return Err("native drain evidence does not match the predecessor".into());
    }
    Ok(RecordPredecessorDrainRequest {
        protocol_revision: REVISION,
        rollout_id: candidate.rollout_id.to_string(),
        predecessor_rollout_id: predecessor.rollout_id.to_string(),
        expected_rollout_state_revision: context.expected_rollout_state_revision,
        candidate_observation_revision: next.observation_revision,
        predecessor_observation_revision: old.observation_revision,
        candidate_artifact_digest: next.candidate_artifact_digest.clone(),
        predecessor_artifact_digest: exit.artifact_digest().to_owned(),
        predecessor_pid: exit.pid(),
        idempotency_key: context.idempotency_key.to_string(),
        trace_id: context.trace_id.clone(),
        correlation_id: context.correlation_id.to_string(),
    })
}

fn validate_snapshots<'a>(
    candidate: &'a ModuleStaticDistributionRollout,
    predecessor: &'a ModuleStaticDistributionRollout,
    node_id: Uuid,
    context: &NativeDrainRecordContext,
) -> Result<
    (
        &'a rustok_modules::ModuleStaticDistributionRolloutAssignment,
        &'a rustok_modules::ModuleStaticDistributionRolloutAssignment,
    ),
    String,
> {
    let [next] = candidate.assignments.as_slice() else {
        return Err("native drain requires a singleton monolith candidate".into());
    };
    let [old] = predecessor.assignments.as_slice() else {
        return Err("native drain requires a singleton monolith predecessor".into());
    };
    let node = node_id.to_string();
    if node_id.is_nil()
        || context.expected_rollout_state_revision == 0
        || (ModuleCommandContext {
            // Only validation here; the transport authenticates the actor.
            actor_id: node_id,
            tenant_id: None,
            trace_id: context.trace_id.clone(),
            correlation_id: context.correlation_id,
            idempotency_key: context.idempotency_key,
        })
        .validate()
        .is_err()
        || candidate.rollout_id.is_nil()
        || predecessor.rollout_id.is_nil()
        || candidate.rollout_id == predecessor.rollout_id
        || candidate.predecessor_rollout_id != Some(predecessor.rollout_id)
        || candidate.transition_kind != ModuleStaticDistributionTransitionKind::Update
        || candidate.status != ModuleStaticDistributionRolloutStatus::Preparing
        || predecessor.status != ModuleStaticDistributionRolloutStatus::Converged
        || next.role != ModuleStaticDistributionRole::Monolith
        || old.role != next.role
        || next.node_id != node
        || old.node_id != node
        || next.phase != ModuleReconciliationPhase::Prepared
        || old.phase != ModuleReconciliationPhase::Active
        || next.observation_revision == 0
        || old.observation_revision == 0
        || next.predecessor_artifact_digest.as_deref()
            != Some(old.candidate_artifact_digest.as_str())
    {
        return Err("native drain does not match the owner's prepared replacement".into());
    }

    Ok((next, old))
}

fn validate_plan_against(
    candidate: &ModuleStaticDistributionRollout,
    predecessor: &ModuleStaticDistributionRollout,
    node_id: Uuid,
    context: &NativeDrainRecordContext,
    active: &ModuleStaticDistributionAssignmentWorkItem,
) -> Result<(), String> {
    let (_, old) = validate_snapshots(candidate, predecessor, node_id, context)?;
    if predecessor.rollout_id != active.rollout.rollout_id
        || predecessor.rollout_revision != active.rollout.rollout_revision
        || predecessor.distribution_release_id != active.rollout.distribution_release_id
        || predecessor.distribution_release_revision != active.rollout.distribution_release_revision
        || predecessor.bundle_root_digest != active.rollout.bundle_root_digest
        || active.assignment.node_id != old.node_id
        || active.assignment.role != old.role
        || active.assignment.phase != ModuleReconciliationPhase::Active
        || active.assignment.candidate_artifact_digest != old.candidate_artifact_digest
        || active.expected_observation_revision != old.observation_revision
    {
        return Err("planned drain does not match the supervisor's retained assignment".into());
    }
    Ok(())
}

fn validate_receipt(
    receipt: &ModuleStaticNativePredecessorDrainReceipt,
    candidate: Uuid,
    predecessor: Uuid,
    node: Uuid,
    idempotency_key: Uuid,
) -> Result<(), String> {
    let valid_digest = receipt
        .evidence_digest
        .strip_prefix("sha256:")
        .is_some_and(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        });
    if receipt.rollout_id != candidate
        || receipt.predecessor_rollout_id != predecessor
        || receipt.node_id != node.to_string()
        || receipt.idempotency_key != idempotency_key
        || !valid_digest
    {
        return Err("native drain receipt does not match the reported exit".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
