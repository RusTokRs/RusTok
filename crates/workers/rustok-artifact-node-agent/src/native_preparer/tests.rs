use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::Utc;
use rustok_artifact_node_transport::{
    ModuleArtifactNodeAgentIdentity, NativeDistributionAgentGrpcService,
    StaticModuleArtifactNodeAgentAuthenticator,
};
use rustok_modules::{
    ModuleStaticDistributionAgentPort, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionRole,
    ModuleStaticDistributionRolloutAssignment, ModuleStaticDistributionRolloutError,
    ModuleStaticDistributionRolloutWorkIdentity,
};
use rustok_runtime::{InstancePlacement, prepare_instance_layout};
use rustok_worker_transport::{
    MutualTlsListenerConfig, PeerCertificateFingerprint, WorkerAdmission,
};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tonic::transport::{Certificate, Identity, server::TcpIncoming};

use super::*;

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn work(node_id: Uuid, bytes: &[u8]) -> ModuleStaticDistributionAssignmentWorkItem {
    let claim_id = Uuid::new_v4();
    let lease_expires_at = Utc::now() + chrono::Duration::minutes(5);
    ModuleStaticDistributionAssignmentWorkItem {
        claim_id,
        lease_expires_at,
        expected_observation_revision: 0,
        rollout: ModuleStaticDistributionRolloutWorkIdentity {
            rollout_id: Uuid::new_v4(),
            rollout_revision: 1,
            status: ModuleStaticDistributionRolloutStatus::Preparing,
            distribution_release_id: Uuid::new_v4(),
            distribution_release_revision: 1,
            composition_revision: 1,
            composition_digest: sha256(b"composition"),
            bundle_reference: "oci://test/role".into(),
            bundle_root_digest: sha256(Uuid::new_v4().as_bytes()),
            role_set_digest: sha256(b"roles"),
            policy_revision: "test".into(),
            executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
        },
        assignment: ModuleStaticDistributionRolloutAssignment {
            node_id: node_id.to_string(),
            role: ModuleStaticDistributionRole::Monolith,
            candidate_artifact_digest: sha256(bytes),
            predecessor_artifact_digest: None,
            ordinal: 0,
            observation_revision: 0,
            phase: ModuleReconciliationPhase::Pending,
            health_evidence: None,
            failure: None,
            reported_by: None,
            last_report_digest: None,
            active_claim_id: Some(claim_id),
            claimed_by_agent: Some("fixture-agent".into()),
            claim_expires_at: Some(lease_expires_at),
        },
    }
}

#[test]
fn preparation_is_bound_to_the_local_node_and_never_reports_health() {
    let node = Uuid::new_v4();
    let pending = work(node, b"verified");
    assert!(preparation_request(Uuid::new_v4(), &pending).is_err());
    let mut mismatched_claim = pending.clone();
    mismatched_claim.assignment.active_claim_id = Some(Uuid::new_v4());
    assert!(preparation_request(node, &mismatched_claim).is_err());
    let mut ready = pending.clone();
    ready.assignment.phase = ModuleReconciliationPhase::Prepared;
    assert!(preparation_request(node, &ready).is_err());
    let request = preparation_request(node, &pending).unwrap();
    assert_eq!(request.operation_id, pending.rollout.rollout_id);
    let report = preparation_report(pending.clone(), None).unwrap();
    assert_eq!(report.phase, ModuleReconciliationPhase::Prepared);
    assert!(report.health_evidence.is_none());
    assert_eq!(report, preparation_report(pending, None).unwrap());
}

struct TestOwner {
    pending: Mutex<VecDeque<ModuleStaticDistributionAssignmentWorkItem>>,
    reports: Mutex<Vec<ModuleStaticDistributionAssignmentReport>>,
    reject_lease: Uuid,
}

#[async_trait]
impl ModuleStaticDistributionAgentPort for TestOwner {
    async fn claim_assignment(
        &self,
        _: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        Err(ModuleStaticDistributionRolloutError::InvalidCommand)
    }

    async fn claim_preparation(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        let Some(mut item) = self.pending.lock().unwrap().pop_front() else {
            return Ok(None);
        };
        assert_eq!(command.node_id, item.assignment.node_id);
        item.assignment.claimed_by_agent = Some(command.agent_id);
        Ok(Some(item))
    }

    async fn heartbeat_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        if command.claim_id == self.reject_lease {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
        Ok(ModuleStaticDistributionAssignmentHeartbeatReceipt {
            claim_id: command.claim_id,
            lease_expires_at: Utc::now() + chrono::Duration::minutes(5),
        })
    }

    async fn report_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentReport,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError>
    {
        assert!(command.health_evidence.is_none());
        let receipt = ModuleStaticDistributionAssignmentReportReceipt {
            rollout_id: command.rollout_id,
            rollout_revision: 1,
            rollout_state_revision: 1,
            rollout_status: ModuleStaticDistributionRolloutStatus::Preparing,
            node_id: command.node_id.clone(),
            role: command.role,
            observation_revision: command.expected_observation_revision + 1,
            phase: command.phase,
            created: true,
        };
        self.reports.lock().unwrap().push(command);
        Ok(receipt)
    }
}

#[tokio::test]
#[ignore = "requires ephemeral mTLS fixtures at RUSTOK_NATIVE_AGENT_TEST_TLS_DIR"]
async fn prepares_only_verified_bytes_and_never_writes_without_a_live_lease() {
    let fixture = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
    let read = |name: &str| std::fs::read(fixture.join(name)).unwrap();
    let layout = InstanceLayout::resolve(
        InstancePlacement::new(fixture.join("native-instance").display().to_string()),
        &fixture,
    )
    .unwrap();
    prepare_instance_layout(&layout).unwrap();
    let node_id = Uuid::new_v4();
    let valid = work(node_id, b"verified");
    let corrupt = work(node_id, b"expected");
    let expired = work(node_id, b"expired");
    for (assignment, bytes) in [
        (&valid, b"verified".as_slice()),
        (&corrupt, b"tampered".as_slice()),
        (&expired, b"expired".as_slice()),
    ] {
        let path = layout
            .deployment_cache_entry(&assignment.assignment.candidate_artifact_digest)
            .unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let owner = Arc::new(TestOwner {
        pending: Mutex::new(VecDeque::from([
            valid.clone(),
            corrupt.clone(),
            expired.clone(),
        ])),
        reports: Mutex::new(Vec::new()),
        reject_lease: expired.claim_id,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let config = MutualTlsListenerConfig::new(
        address,
        read("server.crt"),
        read("server.key"),
        read("ca.crt"),
        RPC_TIMEOUT,
        Duration::from_secs(1),
        2,
        ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
        ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
    )
    .unwrap();
    let auth = StaticModuleArtifactNodeAgentAuthenticator::new([(
        PeerCertificateFingerprint::parse(
            std::str::from_utf8(&read("allowed.sha256")).unwrap().trim(),
        )
        .unwrap(),
        ModuleArtifactNodeAgentIdentity::new(node_id, "preparer").unwrap(),
    )])
    .unwrap();
    let service = NativeDistributionAgentGrpcService::new(
        owner.clone(),
        auth,
        WorkerAdmission::from_listener(&config).unwrap(),
    )
    .into_tonic_service(config.max_message_size);
    let server = tokio::spawn(async move {
        config
            .server()
            .unwrap()
            .add_service(service)
            .serve_with_incoming(TcpIncoming::from(listener))
            .await
            .unwrap();
    });
    let tls = ClientTlsConfig::new()
        .domain_name("localhost")
        .ca_certificate(Certificate::from_pem(read("ca.crt")))
        .identity(Identity::from_pem(read("allowed.crt"), read("allowed.key")));
    let mut preparer = NativeRolePreparer::connect(
        Endpoint::from_shared(format!("https://{address}")).unwrap(),
        tls,
        node_id,
        layout.clone(),
    )
    .await
    .unwrap();
    let path = |item: &ModuleStaticDistributionAssignmentWorkItem| {
        layout
            .platform_role(
                &item.rollout.bundle_root_digest,
                item.assignment.role.as_str(),
            )
            .unwrap()
    };

    assert_eq!(
        preparer.prepare_next().await.unwrap().unwrap().phase,
        ModuleReconciliationPhase::Prepared
    );
    assert_eq!(
        std::fs::read(path(&valid).join("artifact")).unwrap(),
        b"verified"
    );
    assert_eq!(
        preparer.prepare_next().await.unwrap().unwrap().phase,
        ModuleReconciliationPhase::Failed
    );
    assert!(!path(&corrupt).exists());
    assert!(preparer.prepare_next().await.is_err());
    assert!(!path(&expired).exists());
    assert!(preparer.prepare_next().await.unwrap().is_none());
    let reports = owner.reports.lock().unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports[1].failure.as_ref().unwrap().code,
        "native_staged_artifact_invalid"
    );
    server.abort();
}
