use std::sync::Arc;

use async_trait::async_trait;
use rustok_modules::{
    ModuleCommandContext, ModuleReconciliationPhase, ModuleStaticDistributionAgentPort,
    ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRolloutError, ModuleStaticNativeDrainClaimCommand,
    ModuleStaticNativeIngressClaimCommand, ModuleStaticNativeIngressObservationCommand,
    ModuleStaticNativeLaunchClaimCommand, ModuleStaticNativePredecessorDrainCommand,
    ModuleStaticNativeServingLease, ModuleStaticNativeServingReadCommand,
    ModuleStaticNativeServingRenewCommand,
};
use rustok_worker_transport::{WorkerAdmission, peer_certificate_fingerprint};
use tonic::{Request, Response, Status};
use uuid::Uuid;

use crate::proto::native_distribution_agent_service_server::{
    NativeDistributionAgentService, NativeDistributionAgentServiceServer,
};
use crate::proto::{
    ClaimAssignmentRequest, ClaimAssignmentResponse, ClaimPredecessorDrainRequest,
    ClaimPredecessorDrainResponse, ClaimSuccessorIngressRequest, ClaimSuccessorIngressResponse,
    ClaimSuccessorLaunchRequest, ClaimSuccessorLaunchResponse, HeartbeatAssignmentRequest,
    HeartbeatAssignmentResponse, NoAssignment, ReadSuccessorServingRequest,
    RecordPredecessorDrainRequest, RecordPredecessorDrainResponse, RecordRecoveryDrainRequest,
    RecordSuccessorIngressRequest, RecordSuccessorIngressResponse, RenewSuccessorServingRequest,
    ReportAssignmentRequest, ReportAssignmentResponse, SuccessorServingResponse,
    claim_assignment_response, claim_predecessor_drain_response, claim_successor_ingress_response,
    claim_successor_launch_response,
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
        deny_drain_assignment_access(&principal)?;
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
    can_drain: bool,
    actor_id: Uuid,
}

fn native_principal(identity: ModuleArtifactNodeAgentIdentity) -> NativePrincipal {
    // Heartbeats are fenced by claim and owner agent ID. Bind that agent ID
    // to the node even when two deployment entries use the same agent label.
    // Certificate rotation keeps the lease identity for the same tuple.
    let agent_key = Uuid::new_v5(&identity.node_id, identity.agent_id.as_bytes());
    let can_execute = identity.permits_native_execution();
    let can_drain = identity.permits_native_drain();
    let scope = if can_drain {
        "native-drainer"
    } else if can_execute {
        "native-executor"
    } else {
        "native-preparer"
    };
    NativePrincipal {
        node_id: identity.node_id.to_string(),
        agent_id: format!("{scope}:{agent_key}"),
        can_execute,
        can_drain,
        actor_id: Uuid::new_v5(&agent_key, scope.as_bytes()),
    }
}

fn require_serving_executor(principal: &NativePrincipal) -> Result<(), Status> {
    if !principal.can_execute || principal.can_drain {
        return Err(Status::permission_denied(
            "native serving requires the execution identity",
        ));
    }
    Ok(())
}

fn serving_uuid(raw: &str) -> Result<Uuid, Status> {
    Uuid::parse_str(raw)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| Status::invalid_argument("invalid native serving identifier"))
}

fn encode_serving_lease(
    lease: ModuleStaticNativeServingLease,
) -> Result<Response<SuccessorServingResponse>, Status> {
    Ok(Response::new(SuccessorServingResponse {
        protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
        lease_json: serde_json::to_vec(&lease)
            .map_err(|_| Status::internal("could not encode native serving lease"))?,
    }))
}

fn deny_drain_assignment_access(principal: &NativePrincipal) -> Result<(), Status> {
    if principal.can_drain {
        return Err(Status::permission_denied(
            "native drain identity cannot operate assignment leases or reports",
        ));
    }
    Ok(())
}

fn drain_command(
    request: RecordPredecessorDrainRequest,
    principal: &NativePrincipal,
) -> Result<ModuleStaticNativePredecessorDrainCommand, Status> {
    if !principal.can_drain {
        return Err(Status::permission_denied(
            "native drain requires a configured supervisor identity",
        ));
    }
    let parse = |raw: &str| {
        Uuid::parse_str(raw)
            .map_err(|_| Status::invalid_argument("native drain command identifier is invalid"))
    };
    Ok(ModuleStaticNativePredecessorDrainCommand {
        rollout_id: parse(&request.rollout_id)?,
        predecessor_rollout_id: parse(&request.predecessor_rollout_id)?,
        node_id: principal.node_id.clone(),
        expected_rollout_state_revision: request.expected_rollout_state_revision,
        candidate_observation_revision: request.candidate_observation_revision,
        predecessor_observation_revision: request.predecessor_observation_revision,
        candidate_artifact_digest: request.candidate_artifact_digest,
        predecessor_artifact_digest: request.predecessor_artifact_digest,
        predecessor_pid: request.predecessor_pid,
        context: ModuleCommandContext {
            actor_id: principal.actor_id,
            tenant_id: None,
            trace_id: request.trace_id,
            correlation_id: parse(&request.correlation_id)?,
            idempotency_key: parse(&request.idempotency_key)?,
        },
    })
}

fn validate_report_principal(
    report: &ModuleStaticDistributionAssignmentReport,
    principal: &NativePrincipal,
) -> Result<(), Status> {
    deny_drain_assignment_access(principal)?;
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

impl<P: ModuleStaticDistributionAgentPort, A: ModuleArtifactNodeAgentAuthenticator>
    NativeDistributionAgentGrpcService<P, A>
{
    async fn claim_ingress_for(
        &self,
        request: Request<ClaimSuccessorIngressRequest>,
        recovery: bool,
    ) -> Result<Response<ClaimSuccessorIngressResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        require_serving_executor(&principal)?;
        let parse = |input: &str| {
            Uuid::parse_str(input)
                .map_err(|_| Status::invalid_argument("native ingress identifier is invalid"))
        };
        let command = ModuleStaticNativeIngressClaimCommand {
            rollout_id: parse(&request.rollout_id)?,
            publication_key: parse(&request.publication_key)?,
            dispatch_key: parse(&request.dispatch_key)?,
            node_id: principal.node_id,
            actor_id: principal.actor_id,
        };
        let _permit = self.admission.acquire().await?;
        let work = if recovery {
            self.port.claim_native_recovery_ingress(command).await
        } else {
            self.port.claim_native_ingress(command).await
        }
        .map_err(native_owner_status)?;
        use claim_successor_ingress_response::Result as Offered;
        let result = match work {
            Some(work) => Offered::WorkItemJson(
                serde_json::to_vec(&work)
                    .map_err(|_| Status::internal("could not encode native ingress work"))?,
            ),
            None => Offered::NoAssignment(NoAssignment {}),
        };
        Ok(Response::new(ClaimSuccessorIngressResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            result: Some(result),
        }))
    }

    async fn record_ingress_for(
        &self,
        request: Request<RecordSuccessorIngressRequest>,
        recovery: bool,
    ) -> Result<Response<RecordSuccessorIngressResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        require_serving_executor(&principal)?;
        if request.observation_json.len() > 4096 {
            return Err(Status::invalid_argument(
                "native ingress observation is too large",
            ));
        }
        let observation = serde_json::from_slice(&request.observation_json)
            .map_err(|_| Status::invalid_argument("invalid native ingress observation"))?;
        let _permit = self.admission.acquire().await?;
        let command = ModuleStaticNativeIngressObservationCommand {
            observation,
            node_id: principal.node_id,
            actor_id: principal.actor_id,
        };
        let receipt = if recovery {
            self.port.record_native_recovery_ingress(command).await
        } else {
            self.port.record_native_ingress(command).await
        }
        .map_err(native_owner_status)?;
        Ok(Response::new(RecordSuccessorIngressResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            receipt_json: serde_json::to_vec(&receipt).map_err(|_| {
                Status::internal("could not encode native ingress observation receipt")
            })?,
        }))
    }

    async fn read_serving_for(
        &self,
        request: Request<ReadSuccessorServingRequest>,
        recovery: bool,
    ) -> Result<Response<SuccessorServingResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        require_serving_executor(&principal)?;
        let _permit = self.admission.acquire().await?;
        let command = ModuleStaticNativeServingReadCommand {
            rollout_id: serving_uuid(&request.rollout_id)?,
            lease_key: serving_uuid(&request.lease_key)?,
            node_id: principal.node_id,
            executor_id: principal.actor_id,
        };
        let lease = if recovery {
            self.port.read_native_recovery_serving(command).await
        } else {
            self.port.read_native_serving(command).await
        }
        .map_err(native_owner_status)?;
        encode_serving_lease(lease)
    }

    async fn renew_serving_for(
        &self,
        request: Request<RenewSuccessorServingRequest>,
        recovery: bool,
    ) -> Result<Response<SuccessorServingResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        require_serving_executor(&principal)?;
        if request.expected_generation == 0 || request.observation_json.len() > 4096 {
            return Err(Status::invalid_argument(
                "invalid serving generation or observation length",
            ));
        }
        let observation = serde_json::from_slice(&request.observation_json)
            .map_err(|_| Status::invalid_argument("invalid native serving observation"))?;
        let _permit = self.admission.acquire().await?;
        let command = ModuleStaticNativeServingRenewCommand {
            lease_key: serving_uuid(&request.lease_key)?,
            expected_generation: request.expected_generation,
            observation,
            node_id: principal.node_id,
            executor_id: principal.actor_id,
        };
        let lease = if recovery {
            self.port.renew_native_recovery_serving(command).await
        } else {
            self.port.renew_native_serving(command).await
        }
        .map_err(native_owner_status)?;
        encode_serving_lease(lease)
    }

    async fn claim_native_launch_for(
        &self,
        request: Request<ClaimSuccessorLaunchRequest>,
        recovery: bool,
    ) -> Result<Response<ClaimSuccessorLaunchResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        if !principal.can_execute || principal.can_drain {
            return Err(Status::permission_denied(
                "successor launch requires the native execution identity",
            ));
        }
        let parse = |raw: &str| {
            Uuid::parse_str(raw).map_err(|_| {
                Status::invalid_argument("native launch command identifier is invalid")
            })
        };
        let command = ModuleStaticNativeLaunchClaimCommand {
            rollout_id: parse(&request.rollout_id)?,
            signed_evidence_digest: request.signed_evidence_digest,
            dispatch_key: parse(&request.dispatch_key)?,
            node_id: principal.node_id,
            actor_id: principal.actor_id,
        };
        let _permit = self.admission.acquire().await?;
        let work = if recovery {
            self.port.claim_native_recovery_launch(command).await
        } else {
            self.port.claim_native_launch(command).await
        }
        .map_err(native_owner_status)?;
        let result = match work {
            Some(work) => claim_successor_launch_response::Result::WorkItemJson(
                serde_json::to_vec(&work)
                    .map_err(|_| Status::internal("could not encode native launch work"))?,
            ),
            None => claim_successor_launch_response::Result::NoAssignment(NoAssignment {}),
        };
        Ok(Response::new(ClaimSuccessorLaunchResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            result: Some(result),
        }))
    }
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
        deny_drain_assignment_access(&principal)?;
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
    async fn claim_successor_launch(
        &self,
        request: Request<ClaimSuccessorLaunchRequest>,
    ) -> Result<Response<ClaimSuccessorLaunchResponse>, Status> {
        self.claim_native_launch_for(request, false).await
    }

    async fn claim_recovery_launch(
        &self,
        request: Request<ClaimSuccessorLaunchRequest>,
    ) -> Result<Response<ClaimSuccessorLaunchResponse>, Status> {
        self.claim_native_launch_for(request, true).await
    }

    async fn claim_successor_ingress(
        &self,
        request: Request<ClaimSuccessorIngressRequest>,
    ) -> Result<Response<ClaimSuccessorIngressResponse>, Status> {
        self.claim_ingress_for(request, false).await
    }

    async fn claim_recovery_ingress(
        &self,
        request: Request<ClaimSuccessorIngressRequest>,
    ) -> Result<Response<ClaimSuccessorIngressResponse>, Status> {
        self.claim_ingress_for(request, true).await
    }

    async fn record_successor_ingress(
        &self,
        request: Request<RecordSuccessorIngressRequest>,
    ) -> Result<Response<RecordSuccessorIngressResponse>, Status> {
        self.record_ingress_for(request, false).await
    }

    async fn record_recovery_ingress(
        &self,
        request: Request<RecordSuccessorIngressRequest>,
    ) -> Result<Response<RecordSuccessorIngressResponse>, Status> {
        self.record_ingress_for(request, true).await
    }

    async fn read_successor_serving(
        &self,
        request: Request<ReadSuccessorServingRequest>,
    ) -> Result<Response<SuccessorServingResponse>, Status> {
        self.read_serving_for(request, false).await
    }

    async fn renew_successor_serving(
        &self,
        request: Request<RenewSuccessorServingRequest>,
    ) -> Result<Response<SuccessorServingResponse>, Status> {
        self.renew_serving_for(request, false).await
    }

    async fn read_recovery_serving(
        &self,
        request: Request<ReadSuccessorServingRequest>,
    ) -> Result<Response<SuccessorServingResponse>, Status> {
        self.read_serving_for(request, true).await
    }

    async fn renew_recovery_serving(
        &self,
        request: Request<RenewSuccessorServingRequest>,
    ) -> Result<Response<SuccessorServingResponse>, Status> {
        self.renew_serving_for(request, true).await
    }

    async fn claim_predecessor_drain(
        &self,
        request: Request<ClaimPredecessorDrainRequest>,
    ) -> Result<Response<ClaimPredecessorDrainResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        if !principal.can_drain {
            return Err(Status::permission_denied(
                "native drain requires a configured supervisor identity",
            ));
        }
        let command = native_drain_claim(request, principal)?;
        let _permit = self.admission.acquire().await?;
        let work = self
            .port
            .claim_native_drain(command)
            .await
            .map_err(native_owner_status)?;
        encode_native_drain_claim(work.as_ref().map(serde_json::to_vec).transpose())
    }

    async fn claim_recovery_drain(
        &self,
        request: Request<ClaimPredecessorDrainRequest>,
    ) -> Result<Response<ClaimPredecessorDrainResponse>, Status> {
        let principal = self.authenticate(&request)?;
        validate_protocol_revision(request.get_ref().protocol_revision)?;
        require_serving_executor(&principal)?;
        let command = native_drain_claim(request.into_inner(), principal)?;
        let _permit = self.admission.acquire().await?;
        let work = self
            .port
            .claim_native_recovery_drain(command)
            .await
            .map_err(native_owner_status)?;
        encode_native_drain_claim(work.as_ref().map(serde_json::to_vec).transpose())
    }

    async fn record_recovery_drain(
        &self,
        request: Request<RecordRecoveryDrainRequest>,
    ) -> Result<Response<RecordPredecessorDrainResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        require_serving_executor(&principal)?;
        if request.exit_json.len() > 8192 {
            return Err(Status::invalid_argument(
                "Recovery exit evidence exceeds its bound",
            ));
        }
        let exit = serde_json::from_slice(&request.exit_json)
            .map_err(|_| Status::invalid_argument("invalid native Recovery exit evidence"))?;
        let _permit = self.admission.acquire().await?;
        let receipt = self
            .port
            .record_attested_native_recovery_drain(exit, principal.node_id, principal.actor_id)
            .await
            .map_err(native_owner_status)?;
        Ok(Response::new(RecordPredecessorDrainResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            receipt_json: serde_json::to_vec(&receipt)
                .map_err(|_| Status::internal("could not encode native Recovery exit receipt"))?,
        }))
    }

    async fn record_predecessor_drain(
        &self,
        request: Request<RecordPredecessorDrainRequest>,
    ) -> Result<Response<RecordPredecessorDrainResponse>, Status> {
        let principal = self.authenticate(&request)?;
        let request = request.into_inner();
        validate_protocol_revision(request.protocol_revision)?;
        let command = drain_command(request, &principal)?;
        let _permit = self.admission.acquire().await?;
        let receipt = self
            .port
            .record_attested_native_predecessor_drain(command)
            .await
            .map_err(native_owner_status)?;
        Ok(Response::new(RecordPredecessorDrainResponse {
            protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
            receipt_json: serde_json::to_vec(&receipt)
                .map_err(|_| Status::internal("could not encode native drain receipt"))?,
        }))
    }
}

fn native_drain_claim(
    request: ClaimPredecessorDrainRequest,
    principal: NativePrincipal,
) -> Result<ModuleStaticNativeDrainClaimCommand, Status> {
    let parse = |raw: &str| {
        Uuid::parse_str(raw)
            .map_err(|_| Status::invalid_argument("native drain command identifier is invalid"))
    };
    Ok(ModuleStaticNativeDrainClaimCommand {
        predecessor_rollout_id: parse(&request.predecessor_rollout_id)?,
        dispatch_key: parse(&request.dispatch_key)?,
        node_id: principal.node_id,
        actor_id: principal.actor_id,
    })
}

fn encode_native_drain_claim(
    work: Result<Option<Vec<u8>>, serde_json::Error>,
) -> Result<Response<ClaimPredecessorDrainResponse>, Status> {
    let result = match work.map_err(|_| Status::internal("could not encode native drain work"))? {
        Some(bytes) => claim_predecessor_drain_response::Result::WorkItemJson(bytes),
        None => claim_predecessor_drain_response::Result::NoAssignment(NoAssignment {}),
    };
    Ok(Response::new(ClaimPredecessorDrainResponse {
        protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
        result: Some(result),
    }))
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
        Error::LifecycleHookInProgress => {
            Status::aborted("an unresolved lifecycle hook blocks the native rollout")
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
