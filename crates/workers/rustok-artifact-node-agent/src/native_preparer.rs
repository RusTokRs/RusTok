//! Outside-candidate byte preparation. This component does not run payloads
//! or mark a process healthy or active.

use std::time::Duration;

use rustok_artifact_node_transport::{
    ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
    proto::{
        ClaimAssignmentRequest, HeartbeatAssignmentRequest, ReportAssignmentRequest,
        claim_assignment_response,
        native_distribution_agent_service_client::NativeDistributionAgentServiceClient,
    },
};
use rustok_modules::{
    ModuleReconciliationFailure, ModuleReconciliationPhase,
    ModuleStaticDistributionAssignmentHeartbeatReceipt, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionRolloutStatus,
};
use rustok_runtime::{InstanceLayout, RoleMaterializationRequest, materialize_role};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use uuid::Uuid;

const RPC_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const REVISION: u32 = NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION;

pub struct NativeRolePreparer {
    client: NativeDistributionAgentServiceClient<Channel>,
    node_id: Uuid,
    layout: InstanceLayout,
}

impl NativeRolePreparer {
    pub async fn connect(
        endpoint: Endpoint,
        tls: ClientTlsConfig,
        node_id: Uuid,
        layout: InstanceLayout,
    ) -> Result<Self, String> {
        if endpoint.uri().scheme_str() != Some("https") || node_id.is_nil() {
            return Err(
                "native preparation requires an HTTPS controller and non-nil node ID".into(),
            );
        }
        if !std::fs::symlink_metadata(layout.marker()).is_ok_and(|entry| entry.is_file()) {
            return Err("native preparation requires an existing regular instance marker".into());
        }
        let channel = endpoint
            .timeout(RPC_TIMEOUT)
            .connect_timeout(RPC_TIMEOUT)
            .tls_config(tls)
            .map_err(|_| "invalid native controller TLS configuration".to_string())?
            .connect()
            .await
            .map_err(|_| "native controller connection failed".to_string())?;
        Ok(Self {
            client: NativeDistributionAgentServiceClient::new(channel)
                .max_decoding_message_size(ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE)
                .max_encoding_message_size(ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE),
            node_id,
            layout,
        })
    }

    pub async fn prepare_next(
        &mut self,
    ) -> Result<Option<ModuleStaticDistributionAssignmentReportReceipt>, String> {
        let response = self
            .client
            .claim_preparation(ClaimAssignmentRequest {
                protocol_revision: REVISION,
            })
            .await
            .map_err(rpc_error)?
            .into_inner();
        validate_protocol(response.protocol_revision)?;
        let work: ModuleStaticDistributionAssignmentWorkItem = match response.result {
            Some(claim_assignment_response::Result::WorkItemJson(bytes)) => {
                serde_json::from_slice(&bytes)
                    .map_err(|_| "invalid native work item".to_string())?
            }
            Some(claim_assignment_response::Result::NoAssignment(_)) => return Ok(None),
            None => return Err("native claim response is missing its result".into()),
        };
        let request = preparation_request(self.node_id, &work)?;
        // Let the owner revalidate the live lease before touching local disk.
        self.renew(work.claim_id).await?;
        let layout = self.layout.clone();
        let mut materialization =
            tokio::task::spawn_blocking(move || materialize_role(&layout, request));
        let mut heartbeat = tokio::time::interval_at(
            tokio::time::Instant::now() + HEARTBEAT_INTERVAL,
            HEARTBEAT_INTERVAL,
        );
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let result = loop {
            tokio::select! {
                result = &mut materialization => {
                    break result.map_err(|_| "native preparation task did not finish".to_string())?;
                }
                _ = heartbeat.tick() => {
                    if let Err(lease_error) = self.renew(work.claim_id).await {
                        // A blocking copy cannot be cancelled. It may finish
                        // immutable bytes, but an old agent must not report them.
                        if materialization.await.is_err() {
                            tracing::warn!("native preparation task did not finish after lease loss");
                        }
                        return Err(lease_error);
                    }
                }
            }
        };
        if result.is_err() && work.assignment.phase == ModuleReconciliationPhase::Failed {
            // A degraded retry is already failed; the owner does not accept
            // Failed -> Failed or an observer's rewrite of that evidence.
            return Err("native re-preparation failed; owner failure remains recorded".into());
        }
        let failure = result.err().map(|error| {
            use rustok_runtime::RoleMaterializationError as Error;
            let code = match error {
                Error::MissingStagedArtifact(_) => "native_staged_artifact_missing",
                Error::DigestMismatch { .. }
                | Error::UnsafeStagedArtifact(_)
                | Error::ArtifactTooLarge => "native_staged_artifact_invalid",
                Error::InvalidRequest
                | Error::ExistingMaterializationMismatch(_)
                | Error::Layout(_)
                | Error::Io { .. }
                | Error::Receipt { .. } => "native_materialization_failed",
            };
            ModuleReconciliationFailure {
                code: code.into(),
                detail: "exact native role bytes could not be materialized".into(),
            }
        });
        let report = preparation_report(work, failure)?;
        let report_json = serde_json::to_vec(&report)
            .map_err(|_| "could not encode native preparation report".to_string())?;
        let response = self
            .client
            .report_assignment(ReportAssignmentRequest {
                protocol_revision: REVISION,
                report_json,
            })
            .await
            .map_err(rpc_error)?
            .into_inner();
        validate_protocol(response.protocol_revision)?;
        let receipt: ModuleStaticDistributionAssignmentReportReceipt =
            serde_json::from_slice(&response.receipt_json)
                .map_err(|_| "invalid native preparation receipt".to_string())?;
        if receipt.rollout_id != report.rollout_id
            || receipt.node_id != report.node_id
            || receipt.role != report.role
            || receipt.phase != report.phase
            || Some(receipt.observation_revision)
                != report.expected_observation_revision.checked_add(1)
        {
            return Err("native preparation receipt does not match the reported assignment".into());
        }
        Ok(Some(receipt))
    }

    async fn renew(&mut self, claim_id: Uuid) -> Result<(), String> {
        let response = self
            .client
            .heartbeat_assignment(HeartbeatAssignmentRequest {
                protocol_revision: REVISION,
                claim_id: claim_id.to_string(),
            })
            .await
            .map_err(rpc_error)?
            .into_inner();
        validate_protocol(response.protocol_revision)?;
        let receipt: ModuleStaticDistributionAssignmentHeartbeatReceipt =
            serde_json::from_slice(&response.receipt_json)
                .map_err(|_| "invalid native heartbeat receipt".to_string())?;
        if receipt.claim_id != claim_id {
            return Err("native heartbeat did not renew the requested lease".into());
        }
        Ok(())
    }
}

fn preparation_request(
    node_id: Uuid,
    work: &ModuleStaticDistributionAssignmentWorkItem,
) -> Result<RoleMaterializationRequest, String> {
    let assignment = &work.assignment;
    let rollout = &work.rollout;
    let preparable = matches!(
        (rollout.status, assignment.phase),
        (
            ModuleStaticDistributionRolloutStatus::Preparing,
            ModuleReconciliationPhase::Pending
        ) | (
            ModuleStaticDistributionRolloutStatus::Degraded,
            ModuleReconciliationPhase::Pending | ModuleReconciliationPhase::Failed
        )
    );
    if !preparable
        || rollout.executor_mode != ModuleStaticDistributionExecutorMode::StaticNative
        || rollout.rollout_id.is_nil()
        || rollout.distribution_release_id.is_nil()
        || work.claim_id.is_nil()
        || assignment.node_id != node_id.to_string()
        || assignment.active_claim_id != Some(work.claim_id)
        || assignment
            .claimed_by_agent
            .as_deref()
            .is_none_or(str::is_empty)
        || assignment.claim_expires_at != Some(work.lease_expires_at)
        || assignment.observation_revision != work.expected_observation_revision
        || work.expected_observation_revision.checked_add(1).is_none()
    {
        return Err("native preparation claim does not match this node or phase".into());
    }
    Ok(RoleMaterializationRequest {
        operation_id: rollout.rollout_id,
        role: assignment.role.as_str().into(),
        bundle_digest: rollout.bundle_root_digest.clone(),
        artifact_digest: assignment.candidate_artifact_digest.clone(),
    })
}

fn preparation_report(
    work: ModuleStaticDistributionAssignmentWorkItem,
    failure: Option<ModuleReconciliationFailure>,
) -> Result<ModuleStaticDistributionAssignmentReport, String> {
    let phase = if failure.is_some() {
        ModuleReconciliationPhase::Failed
    } else {
        ModuleReconciliationPhase::Prepared
    };
    let rollout = work.rollout;
    let assignment = work.assignment;
    let agent_id = assignment
        .claimed_by_agent
        .ok_or_else(|| "native preparation claim is missing its agent identity".to_string())?;
    Ok(ModuleStaticDistributionAssignmentReport {
        claim_id: work.claim_id,
        rollout_id: rollout.rollout_id,
        node_id: assignment.node_id,
        role: assignment.role,
        candidate_artifact_digest: assignment.candidate_artifact_digest,
        expected_observation_revision: work.expected_observation_revision,
        phase,
        distribution_release_id: rollout.distribution_release_id,
        distribution_release_revision: rollout.distribution_release_revision,
        composition_revision: rollout.composition_revision,
        composition_digest: rollout.composition_digest,
        bundle_root_digest: rollout.bundle_root_digest,
        role_set_digest: rollout.role_set_digest,
        policy_revision: rollout.policy_revision,
        executor_mode: rollout.executor_mode,
        health_evidence: None,
        failure,
        agent_id,
        idempotency_key: Uuid::new_v5(&work.claim_id, b"rustok.native.role.preparation.v1"),
    })
}

fn validate_protocol(revision: u32) -> Result<(), String> {
    if revision != REVISION {
        return Err("native controller protocol revision does not match".into());
    }
    Ok(())
}

fn rpc_error(error: tonic::Status) -> String {
    format!("native controller rejected the RPC ({})", error.code())
}

#[cfg(test)]
mod tests;
