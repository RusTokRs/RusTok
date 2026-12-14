//! Send local clean-exit evidence to the owner using a drain-only certificate.

use rustok_artifact_node_transport::proto::RecordPredecessorDrainRequest;
use rustok_modules::{
    ModuleReconciliationPhase, ModuleStaticDistributionRole, ModuleStaticDistributionRollout,
    ModuleStaticDistributionRolloutStatus, ModuleStaticDistributionTransitionKind,
    ModuleStaticNativePredecessorDrainReceipt,
};
use tokio::time::timeout;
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

fn request_for_exit(
    exit: &ManagedNativeExit,
    candidate: &ModuleStaticDistributionRollout,
    predecessor: &ModuleStaticDistributionRollout,
    node_id: Uuid,
    context: &NativeDrainRecordContext,
) -> Result<RecordPredecessorDrainRequest, String> {
    let [next] = candidate.assignments.as_slice() else {
        return Err("native drain requires a singleton monolith candidate".into());
    };
    let [old] = predecessor.assignments.as_slice() else {
        return Err("native drain requires a singleton monolith predecessor".into());
    };
    let node = node_id.to_string();
    if node_id.is_nil()
        || context.expected_rollout_state_revision == 0
        || context.idempotency_key.is_nil()
        || context.correlation_id.is_nil()
        || candidate.rollout_id.is_nil()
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
        || exit.operation_id != predecessor.rollout_id
        || exit.role != old.role.as_str()
        || exit.artifact_digest() != old.candidate_artifact_digest
        || next.predecessor_artifact_digest.as_deref() != Some(exit.artifact_digest())
    {
        return Err("native drain evidence does not match the owner's prepared replacement".into());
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
