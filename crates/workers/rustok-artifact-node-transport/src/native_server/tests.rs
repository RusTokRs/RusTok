use std::{
    path::PathBuf,
    pin::Pin,
    sync::Mutex,
    task::{Context, Poll},
    time::Duration,
};

use rustok_modules::{
    ModuleReconciliationEvidence, ModuleStaticDistributionAssignmentHeartbeatReceipt,
    ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionRole,
};
use rustok_worker_transport::{MutualTlsListenerConfig, PeerCertificateFingerprint};
use tokio::net::{TcpListener, TcpStream};
use tonic::codegen::tokio_stream::Stream;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity};

use super::*;
use crate::StaticModuleArtifactNodeAgentAuthenticator;
use crate::proto::native_distribution_agent_service_client::NativeDistributionAgentServiceClient;

#[test]
fn native_lease_principal_is_node_scoped_and_stable() {
    let first = ModuleArtifactNodeAgentIdentity::new(Uuid::new_v4(), "agent").unwrap();
    let other = ModuleArtifactNodeAgentIdentity::new(Uuid::new_v4(), "agent").unwrap();
    let original = native_principal(first.clone());
    assert_eq!(native_principal(first.clone()).agent_id, original.agent_id);
    let executor = native_principal(first.with_native_execution());
    assert_eq!(executor.node_id, original.node_id);
    assert_ne!(executor.agent_id, original.agent_id);
    assert!(executor.can_execute);
    assert!(!original.can_execute);
    assert!(original.agent_id.starts_with("native-preparer:"));
    assert!(executor.agent_id.starts_with("native-executor:"));
    assert_ne!(native_principal(other).agent_id, original.agent_id);
}

#[test]
fn native_drain_scope_only_records_as_its_certificate_principal() {
    let identity = ModuleArtifactNodeAgentIdentity::new(Uuid::new_v4(), "agent").unwrap();
    let preparer = native_principal(identity.clone());
    let executor = native_principal(identity.clone().with_native_execution());
    let drainer = native_principal(identity.with_native_drain());
    let input = RecordPredecessorDrainRequest {
        protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
        rollout_id: Uuid::new_v4().to_string(),
        predecessor_rollout_id: Uuid::new_v4().to_string(),
        trace_id: "drain-test".into(),
        correlation_id: Uuid::new_v4().to_string(),
        idempotency_key: Uuid::new_v4().to_string(),
        ..Default::default()
    };
    for principal in [&preparer, &executor] {
        assert_eq!(
            drain_command(input.clone(), principal).unwrap_err().code(),
            tonic::Code::PermissionDenied,
        );
        assert!(deny_drain_assignment_access(principal).is_ok());
    }
    assert!(!drainer.can_execute);
    assert_eq!(
        deny_drain_assignment_access(&drainer).unwrap_err().code(),
        tonic::Code::PermissionDenied,
    );
    let command = drain_command(input.clone(), &drainer).unwrap();
    assert_eq!(command.node_id, drainer.node_id);
    assert_eq!(command.context.actor_id, drainer.actor_id);
    assert_ne!(command.context.actor_id, executor.actor_id);
    assert!(command.context.tenant_id.is_none());

    let mut invalid = input;
    invalid.predecessor_rollout_id.clear();
    assert_eq!(
        drain_command(invalid, &drainer).unwrap_err().code(),
        tonic::Code::InvalidArgument,
    );
}

#[test]
fn errors_are_redacted_and_plain_requests_cannot_enter_owner() {
    let config = StaticModuleArtifactNodeAgentAuthenticator::new([(
        PeerCertificateFingerprint::parse(format!("sha256:{}", "a".repeat(64))).unwrap(),
        ModuleArtifactNodeAgentIdentity::new(Uuid::new_v4(), "agent").unwrap(),
    )])
    .unwrap();
    let port = Arc::new(RecordingPort::default());
    let service = NativeDistributionAgentGrpcService::new(
        port,
        config,
        WorkerAdmission::new(1, Duration::from_secs(1)).unwrap(),
    );
    let error = service.authenticate(&Request::new(())).err().unwrap();
    assert_eq!(error.code(), tonic::Code::Unauthenticated);
    let error = native_owner_status(ModuleStaticDistributionRolloutError::Store(
        "private".into(),
    ));
    assert_eq!(error.code(), tonic::Code::Unavailable);
    assert!(!error.message().contains("private"));
}

#[derive(Default)]
struct RecordingPort {
    claims: Mutex<Vec<ModuleStaticDistributionAssignmentClaimCommand>>,
    preparation_claims: Mutex<Vec<ModuleStaticDistributionAssignmentClaimCommand>>,
    heartbeats: Mutex<Vec<ModuleStaticDistributionAssignmentHeartbeatCommand>>,
    reports: Mutex<Vec<ModuleStaticDistributionAssignmentReport>>,
    launch_claims: Mutex<Vec<ModuleStaticNativeLaunchClaimCommand>>,
    ingress_claims: Mutex<Vec<ModuleStaticNativeIngressClaimCommand>>,
    ingress_observations: Mutex<Vec<ModuleStaticNativeIngressObservationCommand>>,
    recovery_ingress_claims: Mutex<Vec<ModuleStaticNativeIngressClaimCommand>>,
    recovery_ingress_observations: Mutex<Vec<ModuleStaticNativeIngressObservationCommand>>,
    serving_reads: Mutex<Vec<ModuleStaticNativeServingReadCommand>>,
    serving_renewals: Mutex<Vec<ModuleStaticNativeServingRenewCommand>>,
    recovery_serving_reads: Mutex<Vec<ModuleStaticNativeServingReadCommand>>,
    recovery_serving_renewals: Mutex<Vec<ModuleStaticNativeServingRenewCommand>>,
    drain_claims: Mutex<Vec<ModuleStaticNativeDrainClaimCommand>>,
    recovery_drain_claims: Mutex<Vec<ModuleStaticNativeDrainClaimCommand>>,
    recovery_exits: Mutex<Vec<(rustok_modules::ModuleStaticNativeRecoveryExit, String, Uuid)>>,
    drains: Mutex<Vec<ModuleStaticNativePredecessorDrainCommand>>,
}

#[async_trait]
impl ModuleStaticDistributionAgentPort for RecordingPort {
    async fn claim_native_launch(
        &self,
        command: ModuleStaticNativeLaunchClaimCommand,
    ) -> Result<
        Option<rustok_modules::ModuleStaticNativeLaunchWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.launch_claims.lock().unwrap().push(command);
        Ok(None)
    }

    async fn claim_native_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<
        Option<rustok_modules::ModuleStaticNativeIngressWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.ingress_claims.lock().unwrap().push(command);
        Ok(None)
    }

    async fn record_native_ingress(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<
        rustok_modules::ModuleStaticNativeIngressObservationReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        let obs = &command.observation;
        let receipt = rustok_modules::ModuleStaticNativeIngressObservationReceipt {
            rollout_id: obs.rollout_id,
            publication_key: obs.publication_key,
            dispatch_key: obs.dispatch_key,
            evidence_digest: format!("sha256:{}", "b".repeat(64)),
            recorded_at: chrono::Utc::now(),
            valid_until: chrono::Utc::now() + chrono::Duration::seconds(2),
        };
        self.ingress_observations.lock().unwrap().push(command);
        Ok(receipt)
    }

    async fn claim_native_recovery_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<
        Option<rustok_modules::ModuleStaticNativeIngressWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.recovery_ingress_claims.lock().unwrap().push(command);
        Ok(None)
    }

    async fn record_native_recovery_ingress(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<
        rustok_modules::ModuleStaticNativeIngressObservationReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        let obs = &command.observation;
        let receipt = rustok_modules::ModuleStaticNativeIngressObservationReceipt {
            rollout_id: obs.rollout_id,
            publication_key: obs.publication_key,
            dispatch_key: obs.dispatch_key,
            evidence_digest: format!("sha256:{}", "d".repeat(64)),
            recorded_at: chrono::Utc::now(),
            valid_until: chrono::Utc::now() + chrono::Duration::seconds(2),
        };
        self.recovery_ingress_observations
            .lock()
            .unwrap()
            .push(command);
        Ok(receipt)
    }

    async fn read_native_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.serving_reads.lock().unwrap().push(command);
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }

    async fn renew_native_serving(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.serving_renewals.lock().unwrap().push(command);
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }

    async fn read_native_recovery_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.recovery_serving_reads.lock().unwrap().push(command);
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }

    async fn renew_native_recovery_serving(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.recovery_serving_renewals.lock().unwrap().push(command);
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }

    async fn claim_native_drain(
        &self,
        command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<
        Option<rustok_modules::ModuleStaticNativeDrainWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.drain_claims.lock().unwrap().push(command);
        Ok(None)
    }

    async fn claim_native_recovery_drain(
        &self,
        command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<
        Option<rustok_modules::ModuleStaticNativeRecoveryDrainWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.recovery_drain_claims.lock().unwrap().push(command);
        Ok(None)
    }

    async fn record_attested_native_recovery_drain(
        &self,
        exit: rustok_modules::ModuleStaticNativeRecoveryExit,
        node_id: String,
        actor_id: Uuid,
    ) -> Result<
        rustok_modules::ModuleStaticNativePredecessorDrainReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        self.recovery_exits
            .lock()
            .unwrap()
            .push((exit, node_id, actor_id));
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }

    async fn record_attested_native_predecessor_drain(
        &self,
        command: ModuleStaticNativePredecessorDrainCommand,
    ) -> Result<
        rustok_modules::ModuleStaticNativePredecessorDrainReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        let receipt = rustok_modules::ModuleStaticNativePredecessorDrainReceipt {
            rollout_id: command.rollout_id,
            predecessor_rollout_id: command.predecessor_rollout_id,
            node_id: command.node_id.clone(),
            idempotency_key: command.context.idempotency_key,
            evidence_digest: format!("sha256:{}", "d".repeat(64)),
        };
        self.drains.lock().unwrap().push(command);
        Ok(receipt)
    }

    async fn claim_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.claims.lock().unwrap().push(command);
        Ok(None)
    }

    async fn claim_preparation(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.preparation_claims.lock().unwrap().push(command);
        Ok(None)
    }

    async fn heartbeat_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        self.heartbeats.lock().unwrap().push(command);
        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
    }

    async fn report_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentReport,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError>
    {
        self.reports.lock().unwrap().push(command);
        Err(ModuleStaticDistributionRolloutError::StaleRollout)
    }
}

struct Incoming(TcpListener);

impl Stream for Incoming {
    type Item = std::io::Result<TcpStream>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0
            .poll_accept(cx)
            .map(|result| Some(result.map(|(stream, _)| stream)))
    }
}

#[tokio::test]
#[ignore = "requires ephemeral mTLS fixtures at RUSTOK_NATIVE_AGENT_TEST_TLS_DIR"]
async fn native_rpc_requires_its_own_certificate_and_binds_claim_heartbeat_and_report() {
    let fixture = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
    let read = |name: &str| std::fs::read(fixture.join(name)).unwrap();
    let identity = ModuleArtifactNodeAgentIdentity::new(Uuid::new_v4(), "agent").unwrap();
    let principal = native_principal(identity.clone());
    let fingerprint = PeerCertificateFingerprint::parse(
        std::str::from_utf8(&read("allowed.sha256")).unwrap().trim(),
    )
    .unwrap();
    let executor_fingerprint = PeerCertificateFingerprint::parse(
        std::str::from_utf8(&read("executor.sha256"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    let executor = identity.clone().with_native_execution();
    let execution_principal = native_principal(executor.clone());
    let drain_fingerprint = PeerCertificateFingerprint::parse(
        std::str::from_utf8(&read("drainer.sha256")).unwrap().trim(),
    )
    .unwrap();
    let drainer = identity.clone().with_native_drain();
    let drain_principal = native_principal(drainer.clone());
    let auth = StaticModuleArtifactNodeAgentAuthenticator::new([
        (fingerprint, identity),
        (executor_fingerprint, executor),
        (drain_fingerprint, drainer),
    ])
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let listener_config = MutualTlsListenerConfig::new(
        address,
        read("server.crt"),
        read("server.key"),
        read("ca.crt"),
        Duration::from_secs(5),
        Duration::from_secs(1),
        2,
        ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
        ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
    )
    .unwrap();
    let port = Arc::new(RecordingPort::default());
    let service = NativeDistributionAgentGrpcService::new(
        Arc::clone(&port),
        auth,
        WorkerAdmission::from_listener(&listener_config).unwrap(),
    )
    .into_tonic_service(listener_config.max_message_size);
    let server = tokio::spawn(async move {
        listener_config
            .server()
            .unwrap()
            .add_service(service)
            .serve_with_incoming(Incoming(listener))
            .await
            .unwrap();
    });

    let client = |name: &str| {
        let tls = ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(read("ca.crt")))
            .identity(Identity::from_pem(
                read(&format!("{name}.crt")),
                read(&format!("{name}.key")),
            ));
        Endpoint::from_shared(format!("https://{address}"))
            .unwrap()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(5))
            .tls_config(tls)
            .unwrap()
    };
    let make_client = |channel: Channel| NativeDistributionAgentServiceClient::new(channel);
    let mut unlisted = make_client(client("unlisted").connect().await.unwrap());
    let mut allowed = make_client(client("allowed").connect().await.unwrap());
    let mut executor = make_client(client("executor").connect().await.unwrap());
    let mut drainer = make_client(client("drainer").connect().await.unwrap());
    let revision = NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION;
    let claim = ClaimAssignmentRequest {
        protocol_revision: revision,
    };
    assert_eq!(
        unlisted.claim_assignment(claim).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    assert_eq!(
        allowed
            .claim_assignment(ClaimAssignmentRequest {
                protocol_revision: revision + 1
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    assert!(port.claims.lock().unwrap().is_empty());
    assert_eq!(
        unlisted.claim_preparation(claim).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    assert!(port.preparation_claims.lock().unwrap().is_empty());
    let preparation = allowed.claim_preparation(claim).await.unwrap().into_inner();
    assert!(matches!(
        preparation.result,
        Some(claim_assignment_response::Result::NoAssignment(_))
    ));
    assert!(port.claims.lock().unwrap().is_empty());
    assert_eq!(
        *port.preparation_claims.lock().unwrap(),
        [ModuleStaticDistributionAssignmentClaimCommand {
            node_id: principal.node_id.clone(),
            agent_id: principal.agent_id.clone(),
        }]
    );
    assert_eq!(
        allowed.claim_assignment(claim).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    assert!(port.claims.lock().unwrap().is_empty());
    let result = executor.claim_assignment(claim).await.unwrap().into_inner();
    assert!(matches!(
        result.result,
        Some(claim_assignment_response::Result::NoAssignment(_))
    ));
    assert_eq!(
        *port.claims.lock().unwrap(),
        [ModuleStaticDistributionAssignmentClaimCommand {
            node_id: execution_principal.node_id.clone(),
            agent_id: execution_principal.agent_id.clone(),
        }]
    );

    let claim_id = Uuid::new_v4();
    let error = allowed
        .heartbeat_assignment(HeartbeatAssignmentRequest {
            protocol_revision: revision,
            claim_id: claim_id.to_string(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::Aborted);
    assert_eq!(
        *port.heartbeats.lock().unwrap(),
        [ModuleStaticDistributionAssignmentHeartbeatCommand {
            claim_id,
            agent_id: principal.agent_id.clone(),
        }]
    );

    let digest = format!("sha256:{}", "a".repeat(64));
    let mut report = ModuleStaticDistributionAssignmentReport {
        claim_id,
        rollout_id: Uuid::new_v4(),
        node_id: Uuid::new_v4().to_string(),
        role: ModuleStaticDistributionRole::Monolith,
        candidate_artifact_digest: digest.clone(),
        expected_observation_revision: 0,
        phase: ModuleReconciliationPhase::Prepared,
        distribution_release_id: Uuid::new_v4(),
        distribution_release_revision: 1,
        composition_revision: 1,
        composition_digest: digest.clone(),
        bundle_root_digest: digest.clone(),
        role_set_digest: digest,
        policy_revision: "test".into(),
        executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
        health_evidence: None,
        failure: None,
        agent_id: principal.agent_id,
        idempotency_key: Uuid::new_v4(),
    };
    let frame = |report: &ModuleStaticDistributionAssignmentReport| ReportAssignmentRequest {
        protocol_revision: revision,
        report_json: serde_json::to_vec(report).unwrap(),
    };
    assert_eq!(
        allowed
            .report_assignment(frame(&report))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    assert!(port.reports.lock().unwrap().is_empty());
    report.node_id = principal.node_id;
    let agent_id = std::mem::replace(&mut report.agent_id, "another-agent".into());
    assert_eq!(
        allowed
            .report_assignment(frame(&report))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    assert!(port.reports.lock().unwrap().is_empty());
    report.agent_id = agent_id;
    assert_eq!(
        allowed
            .report_assignment(frame(&report))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    assert_eq!(*port.reports.lock().unwrap(), [report.clone()]);

    for phase in [
        ModuleReconciliationPhase::Healthy,
        ModuleReconciliationPhase::Active,
    ] {
        report.phase = phase;
        report.health_evidence = Some(ModuleReconciliationEvidence {
            reference: "test:process".into(),
            digest: report.candidate_artifact_digest.clone(),
        });
        assert_eq!(
            allowed
                .report_assignment(frame(&report))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert_eq!(port.reports.lock().unwrap().len(), 1);

    report.agent_id = execution_principal.agent_id;
    assert_eq!(
        executor
            .report_assignment(frame(&report))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    assert_eq!(port.reports.lock().unwrap().last(), Some(&report));

    let launch = ClaimSuccessorLaunchRequest {
        protocol_revision: revision,
        rollout_id: Uuid::new_v4().to_string(),
        signed_evidence_digest: format!("sha256:{}", "a".repeat(64)),
        dispatch_key: Uuid::new_v4().to_string(),
    };
    for client in [&mut unlisted, &mut allowed, &mut drainer] {
        assert_eq!(
            client
                .claim_successor_launch(launch.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert!(port.launch_claims.lock().unwrap().is_empty());
    assert!(matches!(
        executor
            .claim_successor_launch(launch.clone())
            .await
            .unwrap()
            .into_inner()
            .result,
        Some(claim_successor_launch_response::Result::NoAssignment(_))
    ));
    {
        let calls = port.launch_claims.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].actor_id, execution_principal.actor_id);
        assert_eq!(calls[0].node_id, execution_principal.node_id);
        assert_eq!(calls[0].dispatch_key.to_string(), launch.dispatch_key);
        assert_eq!(
            calls[0].signed_evidence_digest,
            launch.signed_evidence_digest
        );
    }

    let ingress = ClaimSuccessorIngressRequest {
        protocol_revision: revision,
        rollout_id: Uuid::new_v4().to_string(),
        publication_key: Uuid::new_v4().to_string(),
        dispatch_key: Uuid::new_v4().to_string(),
    };
    for client in [&mut unlisted, &mut allowed, &mut drainer] {
        assert_eq!(
            client
                .claim_successor_ingress(ingress.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert!(port.ingress_claims.lock().unwrap().is_empty());
    assert!(matches!(
        executor
            .claim_successor_ingress(ingress.clone())
            .await
            .unwrap()
            .into_inner()
            .result,
        Some(claim_successor_ingress_response::Result::NoAssignment(_))
    ));
    {
        let calls = port.ingress_claims.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].actor_id, execution_principal.actor_id);
        assert_eq!(calls[0].node_id, execution_principal.node_id);
        assert_eq!(
            calls[0].publication_key.to_string(),
            ingress.publication_key
        );
        assert_eq!(calls[0].dispatch_key.to_string(), ingress.dispatch_key);
    }

    let observation = rustok_modules::ModuleStaticNativeIngressObservation {
        rollout_id: ingress.rollout_id.parse().unwrap(),
        publication_key: ingress.publication_key.parse().unwrap(),
        dispatch_key: ingress.dispatch_key.parse().unwrap(),
        process_id: 42,
        ingress_port: 5160,
        backend_port: 5150,
        checked_at: chrono::Utc::now(),
        serving_body_digest: format!("sha256:{}", "a".repeat(64)),
        readiness_body_digest: format!("sha256:{}", "c".repeat(64)),
        readiness_status: rustok_modules::ModuleStaticNativeReadinessStatus::Ok,
    };
    let proof = RecordSuccessorIngressRequest {
        protocol_revision: revision,
        observation_json: serde_json::to_vec(&observation).unwrap(),
    };
    for client in [&mut unlisted, &mut allowed, &mut drainer] {
        assert_eq!(
            client
                .record_successor_ingress(proof.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert!(port.ingress_observations.lock().unwrap().is_empty());
    let recovery_proof = proof.clone();
    let receipt = executor
        .record_successor_ingress(proof)
        .await
        .unwrap()
        .into_inner();
    let receipt: rustok_modules::ModuleStaticNativeIngressObservationReceipt =
        serde_json::from_slice(&receipt.receipt_json).unwrap();
    assert_eq!(receipt.dispatch_key, observation.dispatch_key);
    {
        let calls = port.ingress_observations.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].node_id, execution_principal.node_id);
        assert_eq!(calls[0].actor_id, execution_principal.actor_id);
        assert_eq!(calls[0].observation, observation);
    }

    for client in [&mut unlisted, &mut allowed, &mut drainer] {
        assert_eq!(
            client
                .claim_recovery_ingress(ingress.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
        assert_eq!(
            client
                .record_recovery_ingress(recovery_proof.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert!(port.recovery_ingress_claims.lock().unwrap().is_empty());
    assert!(
        port.recovery_ingress_observations
            .lock()
            .unwrap()
            .is_empty()
    );
    let claimed = executor
        .claim_recovery_ingress(ingress.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(matches!(
        claimed.result,
        Some(claim_successor_ingress_response::Result::NoAssignment(_))
    ));
    let recorded = executor
        .record_recovery_ingress(recovery_proof)
        .await
        .unwrap()
        .into_inner();
    let receipt: rustok_modules::ModuleStaticNativeIngressObservationReceipt =
        serde_json::from_slice(&recorded.receipt_json).unwrap();
    assert_eq!(
        receipt.evidence_digest,
        format!("sha256:{}", "d".repeat(64))
    );
    {
        let claims = port.recovery_ingress_claims.lock().unwrap();
        let observations = port.recovery_ingress_observations.lock().unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].actor_id, execution_principal.actor_id);
        assert_eq!(claims[0].node_id, execution_principal.node_id);
        assert_eq!(
            claims[0].publication_key.to_string(),
            ingress.publication_key
        );
        assert_eq!(observations.len(), 1);
        assert_eq!(observations[0].actor_id, execution_principal.actor_id);
        assert_eq!(observations[0].node_id, execution_principal.node_id);
        assert_eq!(observations[0].observation, observation);
    }
    assert_eq!(port.ingress_claims.lock().unwrap().len(), 1);
    assert_eq!(port.ingress_observations.lock().unwrap().len(), 1);

    let serving_key = Uuid::new_v4();
    let read_request = ReadSuccessorServingRequest {
        protocol_revision: revision,
        rollout_id: ingress.rollout_id,
        lease_key: serving_key.to_string(),
    };
    let renewal = RenewSuccessorServingRequest {
        protocol_revision: revision,
        lease_key: serving_key.to_string(),
        expected_generation: 1,
        observation_json: serde_json::to_vec(&observation).unwrap(),
    };
    for client in [&mut unlisted, &mut allowed, &mut drainer] {
        assert_eq!(
            client
                .read_successor_serving(read_request.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
        assert_eq!(
            client
                .renew_successor_serving(renewal.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
        assert_eq!(
            client
                .read_recovery_serving(read_request.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
        assert_eq!(
            client
                .renew_recovery_serving(renewal.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert_eq!(
        executor
            .read_successor_serving(read_request.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::Aborted
    );
    assert_eq!(
        executor
            .renew_successor_serving(renewal.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::Aborted
    );
    assert_eq!(
        executor
            .read_recovery_serving(read_request)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::Aborted
    );
    assert_eq!(
        executor
            .renew_recovery_serving(renewal)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::Aborted
    );
    {
        let reads = port.serving_reads.lock().unwrap();
        let renewals = port.serving_renewals.lock().unwrap();
        assert_eq!(reads.len(), 1);
        assert_eq!(reads[0].executor_id, execution_principal.actor_id);
        assert_eq!(renewals.len(), 1);
        assert_eq!(renewals[0].executor_id, execution_principal.actor_id);
        assert_eq!(renewals[0].node_id, execution_principal.node_id);
        assert_eq!(renewals[0].expected_generation, 1);
        assert_eq!(renewals[0].observation, observation);
    }
    {
        let recovery_reads = port.recovery_serving_reads.lock().unwrap();
        let recovery_renewals = port.recovery_serving_renewals.lock().unwrap();
        assert_eq!(recovery_reads.len(), 1);
        assert_eq!(recovery_reads[0].executor_id, execution_principal.actor_id);
        assert_eq!(recovery_reads[0].node_id, execution_principal.node_id);
        assert_eq!(recovery_renewals.len(), 1);
        assert_eq!(
            recovery_renewals[0].executor_id,
            execution_principal.actor_id
        );
        assert_eq!(recovery_renewals[0].node_id, execution_principal.node_id);
        assert_eq!(recovery_renewals[0].observation, observation);
    }

    let drain_request = RecordPredecessorDrainRequest {
        protocol_revision: revision,
        rollout_id: Uuid::new_v4().to_string(),
        predecessor_rollout_id: Uuid::new_v4().to_string(),
        expected_rollout_state_revision: 7,
        candidate_observation_revision: 2,
        predecessor_observation_revision: 5,
        candidate_artifact_digest: format!("sha256:{}", "a".repeat(64)),
        predecessor_artifact_digest: format!("sha256:{}", "b".repeat(64)),
        predecessor_pid: 42,
        idempotency_key: Uuid::new_v4().to_string(),
        trace_id: "transport-drain-test".into(),
        correlation_id: Uuid::new_v4().to_string(),
    };
    let drain_claim = ClaimPredecessorDrainRequest {
        protocol_revision: revision,
        predecessor_rollout_id: drain_request.predecessor_rollout_id.clone(),
        dispatch_key: drain_request.idempotency_key.clone(),
    };
    let exit = rustok_modules::ModuleStaticNativeRecoveryExit {
        incumbent: rustok_modules::ModuleStaticNativeLaunchBootReceipt {
            rollout_id: Uuid::parse_str(&drain_claim.predecessor_rollout_id).unwrap(),
            node_id: execution_principal.node_id.clone(),
            dispatch_key: Uuid::new_v4(),
            process_id: 42,
            artifact_digest: format!("sha256:{}", "a".repeat(64)),
            signed_evidence_digest: format!("sha256:{}", "b".repeat(64)),
        },
        recovery_rollout_id: Uuid::new_v4(),
        recovery_dispatch_key: Uuid::parse_str(&drain_claim.dispatch_key).unwrap(),
        retained_artifact_digest: format!("sha256:{}", "c".repeat(64)),
        rollout_state_revision: 7,
        candidate_observation_revision: 2,
        predecessor_observation_revision: 5,
        trace_id: "transport-recovery-exit-test".into(),
        correlation_id: Uuid::new_v4(),
    };
    let request = RecordRecoveryDrainRequest {
        protocol_revision: revision,
        exit_json: serde_json::to_vec(&exit).unwrap(),
    };
    for client in [&mut unlisted, &mut allowed, &mut drainer] {
        assert_eq!(
            client
                .record_recovery_drain(request.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert!(port.recovery_exits.lock().unwrap().is_empty());
    assert_eq!(
        executor
            .record_recovery_drain(request)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::Aborted
    );
    assert_eq!(
        *port.recovery_exits.lock().unwrap(),
        [(
            exit,
            execution_principal.node_id.clone(),
            execution_principal.actor_id
        )]
    );
    for client in [&mut unlisted, &mut allowed, &mut drainer] {
        assert_eq!(
            client
                .claim_recovery_drain(drain_claim.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }
    assert!(port.recovery_drain_claims.lock().unwrap().is_empty());
    let mut invalid_recovery = drain_claim.clone();
    invalid_recovery.dispatch_key = "invalid".into();
    assert_eq!(
        executor
            .claim_recovery_drain(invalid_recovery)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
    assert!(matches!(
        executor
            .claim_recovery_drain(drain_claim.clone())
            .await
            .unwrap()
            .into_inner()
            .result,
        Some(claim_predecessor_drain_response::Result::NoAssignment(_))
    ));
    {
        let calls = port.recovery_drain_claims.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].actor_id, execution_principal.actor_id);
        assert_eq!(calls[0].node_id, execution_principal.node_id);
        assert_eq!(
            calls[0].predecessor_rollout_id.to_string(),
            drain_claim.predecessor_rollout_id
        );
        assert_eq!(calls[0].dispatch_key.to_string(), drain_claim.dispatch_key);
    }

    for client in [&mut unlisted, &mut allowed, &mut executor] {
        assert_eq!(
            client
                .claim_predecessor_drain(drain_claim.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied,
        );
        assert_eq!(
            client
                .record_predecessor_drain(drain_request.clone())
                .await
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied,
        );
    }
    assert!(port.drains.lock().unwrap().is_empty());
    assert!(port.drain_claims.lock().unwrap().is_empty());
    assert!(matches!(
        drainer
            .claim_predecessor_drain(drain_claim.clone())
            .await
            .unwrap()
            .into_inner()
            .result,
        Some(claim_predecessor_drain_response::Result::NoAssignment(_))
    ));
    {
        let calls = port.drain_claims.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].actor_id, drain_principal.actor_id);
        assert_eq!(calls[0].node_id, drain_principal.node_id);
        assert_eq!(calls[0].dispatch_key.to_string(), drain_claim.dispatch_key);
    }
    assert_eq!(
        drainer.claim_assignment(claim).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    assert_eq!(
        drainer.claim_preparation(claim).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    assert_eq!(
        drainer
            .heartbeat_assignment(HeartbeatAssignmentRequest {
                protocol_revision: revision,
                claim_id: claim_id.to_string()
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    assert_eq!(
        drainer
            .report_assignment(frame(&report))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );

    let response = drainer
        .record_predecessor_drain(drain_request.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response.protocol_revision, revision);
    let receipt: rustok_modules::ModuleStaticNativePredecessorDrainReceipt =
        serde_json::from_slice(&response.receipt_json).unwrap();
    assert_eq!(receipt.node_id, drain_principal.node_id);
    assert_eq!(
        receipt.idempotency_key.to_string(),
        drain_request.idempotency_key
    );
    {
        let calls = port.drains.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].context.actor_id, drain_principal.actor_id);
        assert_eq!(calls[0].predecessor_pid, 42);
    }

    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}
