use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use crate::native_lease::RPC_TIMEOUT;
use async_trait::async_trait;
use chrono::Utc;
use rustok_artifact_node_transport::{
    ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, ModuleArtifactNodeAgentIdentity,
    NativeDistributionAgentGrpcService, StaticModuleArtifactNodeAgentAuthenticator,
};
use rustok_modules::{
    ModuleStaticDistributionAgentPort, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand,
    ModuleStaticDistributionAssignmentHeartbeatReceipt, ModuleStaticDistributionRole,
    ModuleStaticDistributionRolloutAssignment, ModuleStaticDistributionRolloutError,
    ModuleStaticDistributionRolloutWorkIdentity,
};
use rustok_runtime::{InstancePlacement, prepare_instance_layout};
use rustok_worker_transport::{
    MutualTlsListenerConfig, PeerCertificateFingerprint, WorkerAdmission,
};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::time::Instant;
use tonic::transport::{Certificate, Identity, server::TcpIncoming};

use super::*;

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

pub(crate) fn work(node_id: Uuid, bytes: &[u8]) -> ModuleStaticDistributionAssignmentWorkItem {
    let claim_id = Uuid::new_v4();
    let lease_expires_at = Utc::now() + chrono::Duration::minutes(5);
    ModuleStaticDistributionAssignmentWorkItem {
        claim_id,
        lease_expires_at,
        expected_observation_revision: 0,
        rollout: ModuleStaticDistributionRolloutWorkIdentity {
            predecessor_rollout_id: None,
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

#[test]
fn lease_window_is_conservative_and_denies_stale_or_mismatched_receipts() {
    let work = work(Uuid::new_v4(), b"verified");
    let sent = Instant::now();
    let received = sent + Duration::from_secs(2);
    let checked = work.lease_expires_at - chrono::Duration::seconds(20);
    let receipt = ModuleStaticDistributionAssignmentHeartbeatReceipt {
        claim_id: work.claim_id,
        lease_checked_at: checked,
        lease_expires_at: work.lease_expires_at,
    };
    let mut lease = NativeAssignmentLease::new(&work);
    for invalid in [
        ModuleStaticDistributionAssignmentHeartbeatReceipt {
            claim_id: Uuid::new_v4(),
            ..receipt.clone()
        },
        ModuleStaticDistributionAssignmentHeartbeatReceipt {
            lease_checked_at: receipt.lease_expires_at,
            ..receipt.clone()
        },
        ModuleStaticDistributionAssignmentHeartbeatReceipt {
            lease_checked_at: receipt.lease_expires_at - chrono::Duration::seconds(301),
            ..receipt.clone()
        },
        ModuleStaticDistributionAssignmentHeartbeatReceipt {
            lease_expires_at: work.lease_expires_at - chrono::Duration::seconds(1),
            ..receipt.clone()
        },
    ] {
        assert!(lease.accept(sent, received, invalid).is_err());
    }
    assert!(
        lease
            .accept(sent, sent + Duration::from_secs(19), receipt.clone())
            .is_err()
    );
    lease.accept(sent, received, receipt.clone()).unwrap();
    assert_eq!(lease.deadline, Some(sent + Duration::from_secs(19)));
    let renewed = ModuleStaticDistributionAssignmentHeartbeatReceipt {
        lease_checked_at: checked + chrono::Duration::seconds(30),
        lease_expires_at: receipt.lease_expires_at + chrono::Duration::seconds(30),
        ..receipt
    };
    assert!(
        lease
            .accept(received, sent + Duration::from_secs(19), renewed)
            .is_err()
    );
}

#[test]
fn same_owner_expiry_cannot_extend_or_revive_a_local_lease() {
    let work = work(Uuid::new_v4(), b"verified");
    let sent = Instant::now();
    let checked = work.lease_expires_at - chrono::Duration::seconds(20);
    let receipt = ModuleStaticDistributionAssignmentHeartbeatReceipt {
        claim_id: work.claim_id,
        lease_checked_at: checked,
        lease_expires_at: work.lease_expires_at,
    };
    let mut lease = NativeAssignmentLease::new(&work);
    lease.accept(sent, sent, receipt.clone()).unwrap();
    let original = sent + Duration::from_secs(19);
    // A delayed repeat with the identical owner expiry/sample would
    // otherwise shift the local deadline forward by five seconds.
    let later = sent + Duration::from_secs(5);
    lease.accept(later, later, receipt.clone()).unwrap();
    assert_eq!(lease.deadline, Some(original));
    // A repeat can shorten, but never extend, the original local budget.
    let shorter = ModuleStaticDistributionAssignmentHeartbeatReceipt {
        lease_checked_at: checked + chrono::Duration::seconds(12),
        ..receipt.clone()
    };
    lease.accept(later, later, shorter).unwrap();
    assert_eq!(lease.deadline, Some(sent + Duration::from_secs(12)));
    let advanced = ModuleStaticDistributionAssignmentHeartbeatReceipt {
        lease_expires_at: receipt.lease_expires_at + chrono::Duration::seconds(10),
        lease_checked_at: checked + chrono::Duration::seconds(10),
        ..receipt
    };
    lease.accept(later, later, advanced.clone()).unwrap();
    assert_eq!(lease.deadline, Some(later + Duration::from_secs(19)));
    let expired = later + Duration::from_secs(19);
    assert!(lease.accept(expired, expired, advanced).is_err());
}

struct TestOwner {
    pending: Mutex<VecDeque<ModuleStaticDistributionAssignmentWorkItem>>,
    reports: Mutex<Vec<ModuleStaticDistributionAssignmentReport>>,
    reject_lease: Uuid,
    stale_receipt: Uuid,
    lose_after_first_renewal: Vec<Uuid>,
    renewals: Mutex<HashMap<Uuid, usize>>,
}

#[async_trait]
impl ModuleStaticDistributionAgentPort for TestOwner {
    async fn claim_assignment(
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
        assert_eq!(item.assignment.phase, ModuleReconciliationPhase::Prepared);
        item.assignment.claimed_by_agent = Some(command.agent_id);
        Ok(Some(item))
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
        let mut renewals = self.renewals.lock().unwrap();
        let count = renewals.entry(command.claim_id).or_default();
        *count += 1;
        if command.claim_id == self.reject_lease
            || (self.lose_after_first_renewal.contains(&command.claim_id) && *count > 1)
        {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
        let now = Utc::now();
        let expires = now + chrono::Duration::minutes(5);
        Ok(ModuleStaticDistributionAssignmentHeartbeatReceipt {
            claim_id: command.claim_id,
            lease_expires_at: expires,
            lease_checked_at: if command.claim_id == self.stale_receipt {
                expires
            } else {
                now
            },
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
    let stale = work(node_id, b"stale clock");
    let lost_after_copy = work(node_id, b"retained verified bytes");
    for (assignment, bytes) in [
        (&valid, b"verified".as_slice()),
        (&corrupt, b"tampered".as_slice()),
        (&expired, b"expired".as_slice()),
        (&stale, b"stale clock".as_slice()),
        (&lost_after_copy, b"retained verified bytes".as_slice()),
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
            stale.clone(),
            lost_after_copy.clone(),
        ])),
        reports: Mutex::new(Vec::new()),
        reject_lease: expired.claim_id,
        stale_receipt: stale.claim_id,
        lose_after_first_renewal: vec![lost_after_copy.claim_id],
        renewals: Mutex::new(HashMap::new()),
    });
    let (endpoint, tls, server) = controller(&fixture, node_id, owner.clone(), false).await;
    let mut preparer = NativeRolePreparer::connect(endpoint, tls, node_id, layout.clone())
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
    assert!(preparer.prepare_next().await.is_err());
    assert!(!path(&stale).exists());
    assert!(preparer.prepare_next().await.is_err());
    assert!(path(&lost_after_copy).join("artifact").is_file());
    assert!(preparer.prepare_next().await.unwrap().is_none());
    let reports = owner.reports.lock().unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports[1].failure.as_ref().unwrap().code,
        "native_staged_artifact_invalid"
    );
    server.abort();
}

async fn controller(
    fixture: &std::path::Path,
    node_id: Uuid,
    owner: Arc<TestOwner>,
    execution: bool,
) -> (Endpoint, ClientTlsConfig, tokio::task::JoinHandle<()>) {
    let read = |name: &str| std::fs::read(fixture.join(name)).unwrap();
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
        {
            let identity = ModuleArtifactNodeAgentIdentity::new(node_id, "fixture").unwrap();
            if execution {
                identity.with_native_execution()
            } else {
                identity
            }
        },
    )])
    .unwrap();
    let service = NativeDistributionAgentGrpcService::new(
        owner,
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
    (
        Endpoint::from_shared(format!("https://{address}")).unwrap(),
        tls,
        server,
    )
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires ephemeral mTLS fixtures"]
async fn managed_first_install_refuses_a_replacement_before_lease() {
    use crate::NativeReadinessObserver;
    use std::collections::BTreeMap;

    let fixture = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
    let layout = InstanceLayout::resolve(
        InstancePlacement::new(
            fixture
                .join(format!("managed-instance-{}", Uuid::new_v4()))
                .display()
                .to_string(),
        ),
        &fixture,
    )
    .unwrap();
    prepare_instance_layout(&layout).unwrap();
    let placeholder = layout.config().join("not-read-by-the-rejected-launch.toml");
    std::fs::write(&placeholder, "[modules]\n").unwrap();
    let environment = BTreeMap::from([
        ("RUSTOK_ENV".into(), "fixture".into()),
        (
            "RUSTOK_CONFIG_DIR".into(),
            layout.config().display().to_string(),
        ),
        (
            "RUSTOK_JWT_KEYRING_FILE".into(),
            placeholder.display().to_string(),
        ),
        (
            "RUSTOK_MODULES_MANIFEST".into(),
            placeholder.display().to_string(),
        ),
        (
            "RUSTOK_CORE_INSTALL_PREPARATION_FILE".into(),
            placeholder.display().to_string(),
        ),
        (
            "RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY".into(),
            "not-used".into(),
        ),
        ("DATABASE_URL".into(), "not-used".into()),
    ]);
    let node_id = Uuid::new_v4();
    let mut replacement = work(node_id, b"fixture");
    replacement.assignment.phase = ModuleReconciliationPhase::Prepared;
    replacement.rollout.predecessor_rollout_id = Some(Uuid::new_v4());
    let rollout_id = replacement.rollout.rollout_id;
    let owner = Arc::new(TestOwner {
        pending: Mutex::new(VecDeque::from([replacement])),
        reports: Mutex::new(Vec::new()),
        reject_lease: Uuid::nil(),
        stale_receipt: Uuid::nil(),
        lose_after_first_renewal: Vec::new(),
        renewals: Mutex::new(HashMap::new()),
    });
    let (endpoint, tls, server) = controller(&fixture, node_id, owner.clone(), true).await;
    let mut observer = NativeReadinessObserver::connect(endpoint, tls, node_id)
        .await
        .unwrap();
    let reserve = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = reserve.local_addr().unwrap().port();

    let denied = observer
        .probe_managed_first_install(rollout_id, &layout, port, &environment)
        .await
        .expect_err("a replacement is outside first-install launch authority");
    assert!(denied.contains("first-install Prepared"));
    assert!(owner.renewals.lock().unwrap().is_empty());
    assert!(owner.reports.lock().unwrap().is_empty());
    server.abort();
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires disposable PostgreSQL serving fixture and ephemeral mTLS"]
async fn exact_serving_core_is_observed_only_under_the_matching_live_lease() {
    use crate::{
        NativeCandidateStatus, NativeReadinessObserver, NativeServingHandoff, NativeServingStatus,
    };
    use std::{collections::BTreeMap, io::Read, process::Stdio};

    let fixture = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
    let config = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_SERVING_TEST_ENV_FILE").unwrap());
    let binary =
        PathBuf::from(std::env::var_os("RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY").unwrap());
    // Only the harness that provisions a disposable database generates this file.
    let env: BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(config).unwrap()).unwrap();
    assert_eq!(
        env.get("RUSTOK_BINDING").map(String::as_str),
        Some("127.0.0.1")
    );
    assert!(
        env.get("DATABASE_URL")
            .unwrap()
            .starts_with("postgres://pilot:")
    );

    let layout = InstanceLayout::resolve(
        InstancePlacement::new(fixture.join("serving-instance").display().to_string()),
        &fixture,
    )
    .unwrap();
    prepare_instance_layout(&layout).unwrap();
    let node_id = Uuid::new_v4();
    let mut current = work(node_id, b"core");
    current.assignment.phase = ModuleReconciliationPhase::Prepared;
    current.assignment.observation_revision = 1;
    current.expected_observation_revision = 1;
    let mut digest = Sha256::new();
    let mut input = std::fs::File::open(&binary).unwrap();
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        let count = input.read(&mut chunk).unwrap();
        if count == 0 {
            break;
        }
        digest.update(&chunk[..count]);
    }
    current.assignment.candidate_artifact_digest =
        format!("sha256:{}", hex::encode(digest.finalize()));
    let staged = layout
        .deployment_cache_entry(&current.assignment.candidate_artifact_digest)
        .unwrap();
    std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
    std::fs::copy(&binary, staged).unwrap();
    let request = RoleMaterializationRequest {
        operation_id: current.rollout.rollout_id,
        role: current.assignment.role.as_str().into(),
        bundle_digest: current.rollout.bundle_root_digest.clone(),
        artifact_digest: current.assignment.candidate_artifact_digest.clone(),
    };
    materialize_role(&layout, request.clone()).unwrap();
    let snapshot = snapshot_native_role_for_probe(&layout, &request).unwrap();

    let mut lost = current.clone();
    lost.claim_id = Uuid::new_v4();
    lost.assignment.active_claim_id = Some(lost.claim_id);
    let mut preflight_revoked = current.clone();
    preflight_revoked.claim_id = Uuid::new_v4();
    preflight_revoked.assignment.active_claim_id = Some(preflight_revoked.claim_id);
    let owner = Arc::new(TestOwner {
        pending: Mutex::new(VecDeque::from([
            current.clone(),
            lost.clone(),
            preflight_revoked.clone(),
        ])),
        reports: Mutex::new(Vec::new()),
        reject_lease: Uuid::nil(),
        stale_receipt: Uuid::nil(),
        lose_after_first_renewal: vec![lost.claim_id, preflight_revoked.claim_id],
        renewals: Mutex::new(HashMap::new()),
    });
    let (endpoint, tls, server) = controller(&fixture, node_id, owner.clone(), true).await;
    let mut client = native_lease::connect(endpoint.clone(), tls.clone())
        .await
        .unwrap();
    let mut claim = async || {
        let response = client
            .claim_assignment(ClaimAssignmentRequest {
                protocol_revision: REVISION,
            })
            .await
            .unwrap()
            .into_inner();
        let Some(claim_assignment_response::Result::WorkItemJson(bytes)) = response.result else {
            panic!("owner returned no candidate");
        };
        serde_json::from_slice::<ModuleStaticDistributionAssignmentWorkItem>(&bytes).unwrap()
    };
    let current = claim().await;
    let lost = claim().await;
    let preflight_revoked = claim().await;
    let mut observer = NativeReadinessObserver::connect(endpoint, tls, node_id)
        .await
        .unwrap();
    let port_guard = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = port_guard.local_addr().unwrap().port();
    drop(port_guard);
    let log_path = fixture.join("serving-core.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let mut child = tokio::process::Command::new(snapshot.executable())
        .env_clear()
        .envs(&env)
        .env("RUSTOK_PORT", port.to_string())
        .env("RUSTOK_INSTANCE_ROOT", layout.root())
        .current_dir(snapshot.working_directory())
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(90);
    let observed = loop {
        match observer
            .observe(&current, &snapshot, &mut child, port)
            .await
        {
            Ok(observed) if observed.status != NativeServingStatus::Unhealthy => break observed,
            other => {
                let exit = child.try_wait().unwrap();
                if exit.is_some() || Instant::now() >= deadline {
                    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                    let lines = log.lines().collect::<Vec<_>>();
                    panic!(
                        "Core did not become ready ({exit:?}): {other:?}\n{}",
                        lines[lines.len().saturating_sub(20)..].join("\n")
                    );
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    };
    assert_eq!(observed.status, NativeServingStatus::Degraded);
    assert_eq!(observed.claim_id, current.claim_id);
    assert_eq!(observed.rollout_id, current.rollout.rollout_id);
    assert_eq!(observed.expected_observation_revision, 1);
    assert_eq!(observed.artifact_digest, snapshot.artifact_digest());

    let handoff = observer
        .observe_and_report_healthy(&current, &snapshot, &mut child, port)
        .await
        .unwrap();
    assert!(matches!(handoff, NativeServingHandoff::NotReady(value)
        if value.status == NativeServingStatus::Degraded));
    let foreign = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let error = observer
        .observe(
            &current,
            &snapshot,
            &mut child,
            foreign.local_addr().unwrap().port(),
        )
        .await
        .unwrap_err();
    assert!(error.contains("unique loopback listener"));
    let error = observer
        .observe_and_report_healthy(&lost, &snapshot, &mut child, port)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        format!(
            "native controller rejected the RPC ({})",
            tonic::Code::Aborted
        )
    );
    assert_eq!(owner.renewals.lock().unwrap().get(&lost.claim_id), Some(&2));

    // Launch the same verified bytes in the separate diagnostic mode, on the
    // same schema the retained Core process just put into service.
    let isolated_env = env
        .iter()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "RUSTOK_ENV"
                    | "RUSTOK_CONFIG_DIR"
                    | "RUSTOK_JWT_KEYRING_FILE"
                    | "DATABASE_URL"
                    | "JWT_ISSUER"
            )
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    let reserve = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let candidate_port = reserve.local_addr().unwrap().port();
    drop(reserve);
    let preflight = observer
        .run_candidate_preflight(&current, &snapshot, candidate_port, &isolated_env)
        .await
        .unwrap();
    assert_eq!(preflight.status, NativeCandidateStatus::Passed);
    assert_eq!(preflight.rollout_id, current.rollout.rollout_id);
    assert_eq!(preflight.claim_id, current.claim_id);
    assert_eq!(preflight.artifact_digest, snapshot.artifact_digest());
    assert_eq!(preflight.expected_observation_revision, 1);
    let mut empty_env = isolated_env.clone();
    let (database_base, _) = isolated_env["DATABASE_URL"].rsplit_once('/').unwrap();
    empty_env.insert(
        "DATABASE_URL".into(),
        format!("{database_base}/digital_case"),
    );
    let unavailable = observer
        .run_candidate_preflight(&current, &snapshot, candidate_port, &empty_env)
        .await
        .unwrap();
    assert_eq!(unavailable.status, NativeCandidateStatus::Unavailable);
    let reaped = TcpListener::bind(("127.0.0.1", candidate_port))
        .await
        .unwrap();
    let foreign_error = observer
        .run_candidate_preflight(
            &current,
            &snapshot,
            reaped.local_addr().unwrap().port(),
            &isolated_env,
        )
        .await
        .unwrap_err();
    assert!(!foreign_error.is_empty());
    drop(reaped);
    let error = observer
        .run_candidate_preflight(&lost, &snapshot, candidate_port, &isolated_env)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        format!(
            "native controller rejected the RPC ({})",
            tonic::Code::Aborted
        )
    );
    let error = observer
        .run_candidate_preflight(&preflight_revoked, &snapshot, candidate_port, &isolated_env)
        .await
        .unwrap_err();
    assert_eq!(
        error,
        format!(
            "native controller rejected the RPC ({})",
            tonic::Code::Aborted
        )
    );
    assert_eq!(
        owner
            .renewals
            .lock()
            .unwrap()
            .get(&preflight_revoked.claim_id),
        Some(&2)
    );
    TcpListener::bind(("127.0.0.1", candidate_port))
        .await
        .unwrap();
    assert!(owner.reports.lock().unwrap().is_empty());
    child.kill().await.unwrap();
    assert!(child.try_wait().unwrap().is_some());
    let error = observer
        .observe(&current, &snapshot, &mut child, port)
        .await
        .unwrap_err();
    assert_eq!(error, "native candidate is no longer running");
    server.abort();
}
