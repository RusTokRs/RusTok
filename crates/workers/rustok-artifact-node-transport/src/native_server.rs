use std::sync::Arc;

use async_trait::async_trait;
use rustok_modules::{
    ModuleReconciliationPhase, ModuleStaticDistributionAgentPort,
    ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRolloutError,
};
use rustok_worker_transport::{WorkerAdmission, peer_certificate_fingerprint};
use tonic::{Request, Response, Status};
use uuid::Uuid;

use crate::proto::native_distribution_agent_service_server::{
    NativeDistributionAgentService, NativeDistributionAgentServiceServer,
};
use crate::proto::{
    ClaimAssignmentRequest, ClaimAssignmentResponse, HeartbeatAssignmentRequest,
    HeartbeatAssignmentResponse, NoAssignment, ReportAssignmentRequest, ReportAssignmentResponse,
    claim_assignment_response,
};
use crate::{
    ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, ModuleArtifactNodeAgentAuthenticator,
    ModuleArtifactNodeAgentIdentity, NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
};

/// mTLS adapter for native role assignments. It exposes no release selection,
/// staging authority, or operator rollout commands.
pub struct NativeDistributionAgentGrpcService<P, A> {
    port: Arc<P>,
    authenticator: A,
    admission: WorkerAdmission,
}

impl<P, A> NativeDistributionAgentGrpcService<P, A> {
    pub fn new(port: Arc<P>, authenticator: A, admission: WorkerAdmission) -> Self {
        Self {
            port,
            authenticator,
            admission,
        }
    }

    pub fn into_tonic_service(
        self,
        configured_max_message_size: usize,
    ) -> NativeDistributionAgentServiceServer<Self> {
        let max_message_size =
            configured_max_message_size.min(ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE);
        NativeDistributionAgentServiceServer::new(self)
            .max_decoding_message_size(max_message_size)
            .max_encoding_message_size(max_message_size)
    }

    fn authenticate<T>(&self, request: &Request<T>) -> Result<NativePrincipal, Status>
    where
        A: ModuleArtifactNodeAgentAuthenticator,
    {
        let fingerprint = peer_certificate_fingerprint(request)?;
        Ok(native_principal(
            self.authenticator.authenticate(&fingerprint)?,
        ))
    }

    async fn claim(
        &self,
        request: Request<ClaimAssignmentRequest>,
        preparation_only: bool,
    ) -> Result<Response<ClaimAssignmentResponse>, Status>
    where
        P: ModuleStaticDistributionAgentPort,
        A: ModuleArtifactNodeAgentAuthenticator,
    {
        let principal = self.authenticate(&request)?;
        validate_protocol_revision(request.get_ref().protocol_revision)?;
        if !preparation_only && !principal.can_execute {
            return Err(Status::permission_denied(
                "native preparation identity cannot claim execution work",
            ));
        }
        let _permit = self.admission.acquire().await?;
        let command = ModuleStaticDistributionAssignmentClaimCommand {
            node_id: principal.node_id,
            agent_id: principal.agent_id,
        };
        let work = if preparation_only {
            self.port.claim_preparation(command).await
        } else {
            self.port.claim_assignment(command).await
        }
        .map_err(native_owner_status)?;
        let result = match work {
            Some(work) => claim_assignment_response::Result::WorkItemJson(
                serde_json::to_vec(&work)
                    .map_err(|_| Status::internal("could not encode native assignment"))?,
            ),
            None => claim_assignment_response::Result::NoAssignment(NoAssignment {}),
        };
        Ok(Response::new(ClaimAssignmentResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            result: Some(result),
        }))
    }
}

struct NativePrincipal {
    node_id: String,
    agent_id: String,
    can_execute: bool,
}

fn native_principal(identity: ModuleArtifactNodeAgentIdentity) -> NativePrincipal {
    // Heartbeats are fenced by claim and owner agent ID. Bind that agent ID
    // to the node even when two deployment entries use the same agent label.
    // Certificate rotation keeps the lease identity for the same tuple.
    let agent_key = Uuid::new_v5(&identity.node_id, identity.agent_id.as_bytes());
    let can_execute = identity.permits_native_execution();
    let scope = if can_execute {
        "native-executor"
    } else {
        "native-preparer"
    };
    NativePrincipal {
        node_id: identity.node_id.to_string(),
        agent_id: format!("{scope}:{agent_key}"),
        can_execute,
    }
}

fn validate_report_principal(
    report: &ModuleStaticDistributionAssignmentReport,
    principal: &NativePrincipal,
) -> Result<(), Status> {
    if report.node_id != principal.node_id || report.agent_id != principal.agent_id {
        return Err(Status::permission_denied(
            "native assignment report principal does not match the mTLS peer",
        ));
    }
    if !principal.can_execute
        && (!matches!(
            report.phase,
            ModuleReconciliationPhase::Prepared | ModuleReconciliationPhase::Failed
        ) || report.health_evidence.is_some())
    {
        return Err(Status::permission_denied(
            "native preparation identity cannot report execution evidence",
        ));
    }
    Ok(())
}

#[async_trait]
impl<P, A> NativeDistributionAgentService for NativeDistributionAgentGrpcService<P, A>
where
    P: ModuleStaticDistributionAgentPort + 'static,
    A: ModuleArtifactNodeAgentAuthenticator + 'static,
{
    async fn claim_assignment(
        &self,
        request: Request<ClaimAssignmentRequest>,
    ) -> Result<Response<ClaimAssignmentResponse>, Status> {
        self.claim(request, false).await
    }

    async fn claim_preparation(
        &self,
        request: Request<ClaimAssignmentRequest>,
    ) -> Result<Response<ClaimAssignmentResponse>, Status> {
        self.claim(request, true).await
    }

    async fn heartbeat_assignment(
        &self,
        request: Request<HeartbeatAssignmentRequest>,
    ) -> Result<Response<HeartbeatAssignmentResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        let claim_id = Uuid::parse_str(&request.claim_id)
            .map_err(|_| Status::invalid_argument("native claim ID must be a UUID"))?;
        // Renewal does not wait for the claim/report semaphore, so a full
        // work queue cannot by itself starve a lease heartbeat.
        let receipt = self
            .port
            .heartbeat_assignment(ModuleStaticDistributionAssignmentHeartbeatCommand {
                claim_id,
                agent_id: principal.agent_id,
            })
            .await
            .map_err(native_owner_status)?;
        Ok(Response::new(HeartbeatAssignmentResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            receipt_json: serde_json::to_vec(&receipt)
                .map_err(|_| Status::internal("could not encode native heartbeat receipt"))?,
        }))
    }

    async fn report_assignment(
        &self,
        request: Request<ReportAssignmentRequest>,
    ) -> Result<Response<ReportAssignmentResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        let report = serde_json::from_slice(&request.report_json)
            .map_err(|_| Status::invalid_argument("native assignment report is invalid"))?;
        validate_report_principal(&report, &principal)?;
        let _permit = self.admission.acquire().await?;
        let receipt = self
            .port
            .report_assignment(report)
            .await
            .map_err(native_owner_status)?;
        Ok(Response::new(ReportAssignmentResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            receipt_json: serde_json::to_vec(&receipt).map_err(|_| {
                Status::internal("could not encode native assignment report receipt")
            })?,
        }))
    }
}

fn validate_protocol_revision(revision: u32) -> Result<(), Status> {
    if revision != NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION {
        return Err(Status::failed_precondition(
            "native distribution agent protocol revision does not match",
        ));
    }
    Ok(())
}

fn native_owner_status(error: ModuleStaticDistributionRolloutError) -> Status {
    use ModuleStaticDistributionRolloutError as Error;
    match error {
        Error::AuthorizationDenied(_) => {
            Status::permission_denied("native rollout authorization was denied")
        }
        Error::ClaimConflict
        | Error::ObservationRevisionConflict { .. }
        | Error::IdempotencyConflict
        | Error::ReleaseRevisionConflict
        | Error::ReleaseChanged
        | Error::RevisionConflict { .. }
        | Error::RolloutInProgress => Status::aborted("native assignment operation conflicted"),
        Error::InvalidCommand
        | Error::InvalidTopology
        | Error::ObservationIdentityMismatch
        | Error::InvalidTransition => {
            Status::invalid_argument("native assignment command is invalid")
        }
        Error::Store(_) | Error::TopologyResolution(_) => {
            Status::unavailable("native rollout owner is unavailable")
        }
        Error::NoRolloutChange
        | Error::StaleRollout
        | Error::TerminalRollout
        | Error::RolloutNotFound
        | Error::InstallRolloutCommandMissing
        | Error::RecoveryUnavailable
        | Error::AssignmentNotFound
        | Error::LeaseOverflow
        | Error::RevisionOverflow => {
            Status::failed_precondition("native assignment is not eligible")
        }
    }
}

#[cfg(test)]
mod tests;
