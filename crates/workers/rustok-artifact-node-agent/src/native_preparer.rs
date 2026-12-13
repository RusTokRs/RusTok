//! Outside-candidate byte preparation and optional offline startup evidence.
//! Neither mode marks a process healthy or active.

use rustok_artifact_node_transport::proto::{
    ClaimAssignmentRequest, ReportAssignmentRequest, claim_assignment_response,
};
use rustok_modules::{
    ModuleReconciliationFailure, ModuleReconciliationPhase,
    ModuleStaticDistributionAssignmentReport, ModuleStaticDistributionAssignmentReportReceipt,
    ModuleStaticDistributionAssignmentWorkItem, ModuleStaticDistributionExecutorMode,
    ModuleStaticDistributionRolloutStatus,
};
use rustok_runtime::{
    InstanceLayout, RoleMaterializationRequest, materialize_role, snapshot_native_role_for_probe,
};
use tonic::transport::{ClientTlsConfig, Endpoint};
use uuid::Uuid;

use crate::native_lease::{
    self, NativeAssignmentLease, NativeClient, REVISION, rpc_error, validate_protocol,
};

mod startup_probe;
#[cfg(test)]
pub(crate) use tests::work as test_work;

pub struct NativeRolePreparer {
    client: NativeClient,
    node_id: Uuid,
    layout: InstanceLayout,
    startup_probe: bool,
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
        Ok(Self {
            client: native_lease::connect(endpoint, tls).await?,
            node_id,
            layout,
            startup_probe: false,
        })
    }

    pub fn with_startup_probe(mut self, startup_probe: bool) -> Self {
        self.startup_probe = startup_probe;
        self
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
        let mut lease = NativeAssignmentLease::new(&work);
        lease.renew(&mut self.client).await?;
        let layout = self.layout.clone();
        let startup_probe = self.startup_probe;
        let mut materialization = tokio::task::spawn_blocking(move || {
            materialize_role(&layout, request.clone())?;
            startup_probe
                .then(|| snapshot_native_role_for_probe(&layout, &request))
                .transpose()
        });
        let result = match lease.watch(&mut self.client, &mut materialization).await {
            Ok(result) => {
                result.map_err(|_| "native preparation task did not finish".to_string())?
            }
            Err(lease_error) => {
                // A blocking copy cannot be cancelled. It may finish
                // immutable bytes, but an old agent must not report them.
                if materialization.await.is_err() {
                    tracing::warn!("native preparation task did not finish after lease loss");
                }
                return Err(lease_error);
            }
        };
        let failure = match result {
            Ok(Some(snapshot)) => {
                // Revalidate after copying, then supervise the observation
                // under the remaining live lease.
                lease.renew(&mut self.client).await?;
                match lease
                    .watch(&mut self.client, startup_probe::run(snapshot))
                    .await?
                {
                    Ok(response) => {
                        tracing::info!(
                            composition_hash = %response.composition_hash,
                            "exact native child answered its offline startup challenge"
                        );
                        None
                    }
                    Err(error) => Some(ModuleReconciliationFailure {
                        code: "native_startup_probe_failed".into(),
                        detail: error.to_string(),
                    }),
                }
            }
            Ok(None) => None,
            Err(error) => Some(materialization_failure(error)),
        };
        if failure.is_some() && work.assignment.phase == ModuleReconciliationPhase::Failed {
            // A degraded retry is already failed; the owner does not accept
            // Failed -> Failed or an observer's rewrite of that evidence.
            return Err("native re-preparation failed; owner failure remains recorded".into());
        }
        // The owner can discard a rollout while local work is in flight.
        // Renew after any observation (including non-executing preparation)
        // before the report; the owner checks the lease again atomically.
        lease.renew(&mut self.client).await?;
        let rollout_revision = work.rollout.rollout_revision;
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
            || receipt.rollout_revision != rollout_revision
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
}

fn materialization_failure(
    error: rustok_runtime::RoleMaterializationError,
) -> ModuleReconciliationFailure {
    use rustok_runtime::RoleMaterializationError as Error;
    let code = match error {
        Error::MissingStagedArtifact(_) => "native_staged_artifact_missing",
        Error::DigestMismatch { .. } | Error::UnsafeStagedArtifact(_) | Error::ArtifactTooLarge => {
            "native_staged_artifact_invalid"
        }
        Error::InvalidRequest
        | Error::ExistingMaterializationMismatch(_)
        | Error::ProbeSnapshotUnsupported
        | Error::Layout(_)
        | Error::Io { .. }
        | Error::Receipt { .. } => "native_materialization_failed",
    };
    ModuleReconciliationFailure {
        code: code.into(),
        detail: "exact native role bytes could not be materialized".into(),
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

#[cfg(test)]
mod tests;
