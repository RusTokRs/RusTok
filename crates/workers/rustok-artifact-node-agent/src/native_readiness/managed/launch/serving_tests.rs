use super::*;
use crate::native_readiness::managed::tests::snapshot;
use async_trait::async_trait;
use rustok_artifact_node_transport::{
    ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, ModuleArtifactNodeAgentIdentity,
    NativeDistributionAgentGrpcService, StaticModuleArtifactNodeAgentAuthenticator,
};
use rustok_modules::{
    ModuleStaticDistributionAgentPort, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand,
    ModuleStaticDistributionAssignmentHeartbeatReceipt, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionRolloutError, ModuleStaticNativeIngressClaimCommand,
    ModuleStaticNativeIngressObservationCommand, ModuleStaticNativeServingReadCommand,
    ModuleStaticNativeServingRenewCommand,
};
use rustok_worker_transport::{
    MutualTlsListenerConfig, PeerCertificateFingerprint, WorkerAdmission,
};
use std::{
    io::{BufRead as _, Write as _},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::sleep_until,
};
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity, server::TcpIncoming};

const BACKEND_PORT: &str = "RUSTOK_TEST_SUCCESSOR_PROXY_PORT";
const PROXY_FRAMES: &str = "RUSTOK_TEST_SUCCESSOR_PROXY_FRAMES";
const BASIC: &str = r#"{"status":"ok","app":"rustok","version":"fixture"}"#;
const READY: &str = r#"{"status":"ok"}"#;

#[tokio::test]
async fn proxy_child_fixture() {
    let Ok(port) = std::env::var(BACKEND_PORT) else {
        return;
    };
    let listener = TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    let frames = std::env::var(PROXY_FRAMES).unwrap();
    let business = Arc::new(AtomicBool::new(frames == "Q"));
    let gate = business.clone();
    let pipe = tokio::task::spawn_blocking(move || {
        let mut input = std::io::stdin().lock();
        let mut frame = Vec::new();
        let mut out = std::io::stdout().lock();
        out.write_all(b"fixture-bound\n").unwrap();
        out.flush().unwrap();
        for prefix in frames.as_bytes() {
            input.read_until(b'\n', &mut frame).unwrap();
            assert_eq!(frame.first(), Some(&prefix.to_ascii_uppercase()));
            if *prefix == b'V' {
                gate.store(true, Ordering::Release);
            }
            if prefix.is_ascii_uppercase() {
                out.write_all(&frame).unwrap();
                out.flush().unwrap();
            }
            frame.clear();
        }
        assert_eq!(input.read_until(b'\n', &mut frame).unwrap(), 0);
    });
    tokio::pin!(pipe);
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            done = &mut pipe => { done.unwrap(); break; }
            _ = sessions.join_next(), if !sessions.is_empty() => {}
            socket = listener.accept() => {
                let business = business.clone();
                sessions.spawn(async move {
                    let mut socket = BufReader::new(socket.unwrap().0);
                    let mut line = String::new();
                    socket.read_line(&mut line).await.unwrap();
                    let request = line.clone();
                    while !line.is_empty() && line != "\r\n" {
                        line.clear();
                        socket.read_line(&mut line).await.unwrap();
                    }
                    let (status, payload) = if request.starts_with("GET /health/ready ") {
                        ("200 OK", READY)
                    } else if request.starts_with("GET /health ") {
                        if business.load(Ordering::Acquire) {
                            ("200 OK", BASIC)
                        } else {
                            ("503 Service Unavailable", "{}")
                        }
                    } else {
                        return;
                    };
                    // This extra connection deliberately stays open after the
                    // HTTP checks, so the parent can verify withdrawal by EOF.
                    if socket.get_mut().write_all(format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{payload}",
                        payload.len()
                    ).as_bytes()).await.is_ok() {
                        let _closed = socket.read_u8().await;
                    }
                });
            }
        }
    }
}

struct ProxyOwner {
    bridge: Mutex<ModuleStaticNativeIngressWorkItem>,
    lease: Mutex<Option<ModuleStaticNativeServingLease>>,
    recorded: AtomicBool,
    revoked: AtomicBool,
    check_unbound_on_first_claim: bool,
}

#[async_trait]
impl ModuleStaticDistributionAgentPort for ProxyOwner {
    async fn claim_native_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        if self.revoked.load(Ordering::Acquire) {
            return Ok(None);
        }
        let first_port = {
            let work = self.bridge.lock().unwrap();
            (self.check_unbound_on_first_claim && work.dispatch_key.is_nil())
                .then_some(work.ingress_port)
        };
        if let Some(port) = first_port {
            assert!(
                TcpStream::connect(("127.0.0.1", port)).await.is_err(),
                "temporary proxy bound before the owner acknowledged publication"
            );
        }
        let mut work = self.bridge.lock().unwrap();
        assert_eq!(command.rollout_id, work.boot.rollout_id);
        assert_eq!(command.node_id, work.boot.node_id);
        assert_eq!(command.publication_key, work.publication_key);
        if work.dispatch_key.is_nil() {
            work.dispatch_key = command.dispatch_key;
        }
        assert_eq!(command.dispatch_key, work.dispatch_key);
        work.issued_at = chrono::Utc::now();
        Ok((work.issued_at < work.expires_at).then(|| work.clone()))
    }

    async fn record_native_ingress(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        let bridge = self.bridge.lock().unwrap();
        let proof = command.observation;
        verify_probe(&proof, &bridge);
        assert!(!self.recorded.swap(true, Ordering::AcqRel));
        Ok(ModuleStaticNativeIngressObservationReceipt {
            rollout_id: proof.rollout_id,
            publication_key: proof.publication_key,
            dispatch_key: proof.dispatch_key,
            evidence_digest: format!("sha256:{}", "a".repeat(64)),
            recorded_at: chrono::Utc::now(),
            valid_until: bridge.expires_at,
        })
    }

    async fn read_native_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        let lease = self
            .lease
            .lock()
            .unwrap()
            .clone()
            .expect("explicit serving offer");
        assert_eq!(command.lease_key, lease.lease_key);
        assert_eq!(command.node_id, lease.bridge.boot.node_id);
        assert_eq!(command.rollout_id, lease.bridge.boot.rollout_id);
        let now = chrono::Utc::now();
        if self.revoked.load(Ordering::Acquire) || now >= lease.expires_at {
            return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "fixture lease withdrawn".into(),
            ));
        }
        Ok(ModuleStaticNativeServingLease {
            issued_at: now,
            ..lease
        })
    }

    async fn renew_native_serving(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        let mut shared = self.lease.lock().unwrap();
        let lease = shared.as_mut().unwrap();
        assert_eq!(command.lease_key, lease.lease_key);
        assert_eq!(command.expected_generation, lease.generation);
        assert_eq!(command.node_id, lease.bridge.boot.node_id);
        verify_probe(&command.observation, &lease.bridge);
        assert!(command.observation.checked_at > lease.issued_at);
        let now = chrono::Utc::now();
        assert!(now < lease.expires_at);
        if self.revoked.load(Ordering::Acquire) {
            return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "fixture lease withdrawn".into(),
            ));
        }
        lease.generation += 1;
        lease.issued_at = now;
        lease.expires_at = now + chrono::Duration::seconds(4);
        Ok(lease.clone())
    }

    async fn claim_assignment(
        &self,
        _: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        panic!("successor must not claim an ordinary assignment")
    }
    async fn claim_preparation(
        &self,
        _: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        panic!("successor must not claim preparation")
    }
    async fn heartbeat_assignment(
        &self,
        _: ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        panic!("successor serving does not heartbeat an ordinary assignment")
    }
    async fn report_assignment(
        &self,
        _: ModuleStaticDistributionAssignmentReport,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError>
    {
        panic!("successor ingress never reports Active")
    }
}

fn verify_probe(
    proof: &ModuleStaticNativeIngressObservation,
    bridge: &ModuleStaticNativeIngressWorkItem,
) {
    assert_eq!(proof.rollout_id, bridge.boot.rollout_id);
    assert_eq!(proof.publication_key, bridge.publication_key);
    assert_eq!(proof.dispatch_key, bridge.dispatch_key);
    assert_eq!(proof.process_id, bridge.boot.process_id);
    assert_eq!(proof.ingress_port, bridge.ingress_port);
    assert_eq!(proof.backend_port, bridge.backend_port);
    assert_eq!(
        proof.readiness_status,
        ModuleStaticNativeReadinessStatus::Ok
    );
    assert_eq!(
        proof.serving_body_digest,
        format!("sha256:{}", hex::encode(Sha256::digest(BASIC)))
    );
    assert_eq!(
        proof.readiness_body_digest,
        format!("sha256:{}", hex::encode(Sha256::digest(READY)))
    );
}

async fn spawn_proxy_fixture(root: &Path, frames: &str) -> ManagedSuccessorBoot {
    let snapshot = snapshot(root);
    let mut fence = FirstInstallFence::acquire(root).unwrap();
    let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = backend.local_addr().unwrap().port();
    drop(backend);
    let mut command = crate::native_process::command(&snapshot).unwrap();
    command.env(PROXY_FRAMES, frames);
    let child = command
        .args([
            "--exact",
            "native_readiness::managed::launch::serving_tests::proxy_child_fixture",
        ])
        .env(BACKEND_PORT, port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    fence.child_started = true;
    let mut child = OwnedNativeChild::from_spawned(child).unwrap();
    let mut output = BufReader::new(child.take_stdout().unwrap());
    timeout(Duration::from_secs(10), async {
        loop {
            let mut line = String::new();
            assert!(output.read_line(&mut line).await.unwrap() > 0);
            if line.ends_with("fixture-bound\n") {
                break;
            }
        }
    })
    .await
    .unwrap();

    let node = Uuid::new_v4();
    let receipt = ModuleStaticNativeLaunchBootReceipt {
        rollout_id: snapshot.operation_id(),
        node_id: node.to_string(),
        dispatch_key: Uuid::new_v4(),
        signed_evidence_digest: format!("sha256:{}", "b".repeat(64)),
        artifact_digest: snapshot.artifact_digest().to_owned(),
        process_id: child.id().unwrap(),
    };
    let http = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    let control = ControlPipe::start_owned(
        child.take_stdin().unwrap(),
        Instant::now() + Duration::from_secs(30),
        child.stop_handle(),
    )
    .unwrap();
    ManagedSuccessorBoot {
        control,
        child,
        snapshot,
        fence,
        receipt,
        output,
        recovery: false,
        admission_attempted: false,
        admitted_worker_key: None,
        traffic_attempted: false,
        admitted_traffic_key: None,
        ingress_attempted: false,
        ingress_cleanup_uncertain: false,
        serving_attempted: false,
        loopback_port: port,
        http,
    }
}

#[tokio::test]
async fn unexpected_clean_exit_or_unconfirmed_ingress_cannot_release_launch_fence() {
    struct TestRoot(PathBuf);
    impl Drop for TestRoot {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                tracing::warn!(%error, "could not remove successor drain fixture");
            }
        }
    }
    for already_reaped in [true, false] {
        let root =
            TestRoot(std::env::temp_dir().join(format!("rustok-drain-fence-{}", Uuid::new_v4())));
        std::fs::create_dir(&root.0).unwrap();
        let mut boot = spawn_proxy_fixture(&root.0, "").await;
        let port = boot.loopback_port;
        if already_reaped {
            // Exit code zero is not evidence that this supervisor requested
            // the authorized stop. Simulate unexpected loss of the pipe.
            boot.control.withdraw_and_join().await.unwrap();
            assert!(boot.child.wait().await.unwrap().success());
        } else {
            // A cancelled borrowed ingress supervisor cannot prove all
            // forwarded connections joined; terminate without freeing fence.
            boot.ingress_cleanup_uncertain = true;
        }
        assert!(boot.drain().await.is_err());
        assert!(FirstInstallFence::acquire(&root.0).is_err());
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    }
}

#[tokio::test]
async fn update_and_recovery_worker_pipes_expire_without_supervisor_polling() {
    let root = tempfile_root("successor-control-expiry");
    for (mode, frames) in [(false, "U"), (true, "R")] {
        let run = root.join(frames);
        std::fs::create_dir(&run).unwrap();
        let mut boot = spawn_proxy_fixture(&run, frames).await;
        boot.recovery = mode;
        boot.bound_hold(Instant::now() + Duration::from_secs(1))
            .unwrap();
        let command = ModuleStaticNativeWorkerConsumeCommand {
            boot: boot.receipt.clone(),
            admission_key: Uuid::new_v4(),
            worker_evidence_digest: format!("sha256:{}", "d".repeat(64)),
        };
        boot.confirm_worker_admission(command).await.unwrap();
        // Keep the guard alive without polling a supervisor or its RPCs.
        let observed = timeout(Duration::from_secs(4), boot.child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(observed.success());
        assert!(boot.drain().await.is_err());
        assert!(FirstInstallFence::acquire(&run).is_err());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn cancelling_worker_ack_closes_exact_child_and_preserves_fence() {
    let root = tempfile_root("successor-unconfirmed-admission");
    let mut boot = spawn_proxy_fixture(&root, "u").await;
    let command = ModuleStaticNativeWorkerConsumeCommand {
        boot: boot.receipt.clone(),
        admission_key: Uuid::new_v4(),
        worker_evidence_digest: format!("sha256:{}", "d".repeat(64)),
    };
    assert!(
        timeout(
            Duration::from_millis(200),
            boot.confirm_worker_admission(command)
        )
        .await
        .is_err()
    );
    assert!(
        timeout(Duration::from_secs(4), boot.child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert!(boot.drain().await.is_err());
    assert!(FirstInstallFence::acquire(&root).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

fn tempfile_root(prefix: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("rustok-{prefix}-{}", Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    root
}

#[tokio::test]
async fn loopback_window_waits_for_independent_decision_then_drains_the_exact_pid() {
    struct Root(PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                tracing::warn!(%error, "could not remove the loopback test directory");
            }
        }
    }
    let root = Root(std::env::temp_dir().join(format!("rustok-traffic-{}", Uuid::new_v4())));
    std::fs::create_dir(&root.0).unwrap();
    let boot = spawn_proxy_fixture(&root.0, "UV").await;
    let port = boot.loopback_port;
    let pid = boot.receipt.process_id;
    let http = boot.http.clone();
    let worker_key = Uuid::new_v4();
    let handoff = rustok_runtime::NativeUpdateWorkerHandoff {
        rollout_id: boot.receipt.rollout_id,
        admission: ManagedUpdateWorkerAdmission {
            launch_dispatch: boot.receipt.dispatch_key,
            process_id: pid,
            admission_key: worker_key,
            worker_evidence_digest: format!("sha256:{}", "d".repeat(64)),
        },
        expires_unix_ms: (chrono::Utc::now() + chrono::Duration::seconds(4)).timestamp_millis(),
    };

    let policy_client = http.clone();
    let lifecycle = boot.supervise_worker_traffic(
        std::future::ready(Ok(handoff)),
        move |observation| async move {
            assert_eq!(observation.boot.process_id, pid);
            assert_eq!(observation.loopback_port, port);
            assert_eq!(observation.worker_admission_key, worker_key);
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(
                loopback_reply(&policy_client, port, "/health")
                    .await
                    .unwrap()
                    .0,
                reqwest::StatusCode::SERVICE_UNAVAILABLE
            );
            Ok(Some(ModuleStaticNativeTrafficHandoff {
                observation,
                decision_key: Uuid::new_v4(),
                attestation_digest: format!("sha256:{}", "e".repeat(64)),
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(2),
            }))
        },
        std::future::pending(),
        Duration::from_secs(8),
    );
    let probe = async {
        timeout(Duration::from_secs(6), async {
            loop {
                if let Ok((status, _)) = loopback_reply(&http, port, "/health").await
                    && status == reqwest::StatusCode::OK
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
    };
    let (outcome, ()) = tokio::join!(lifecycle, probe);
    assert!(
        outcome
            .unwrap_err()
            .starts_with("successor loopback window expired without a serving transition")
    );
    assert!(FirstInstallFence::acquire(&root.0).is_err());
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

async fn proxy_controller(
    fixtures: &Path,
    node: Uuid,
    owner: Arc<ProxyOwner>,
) -> (NativeReadinessObserver, tokio::task::JoinHandle<()>) {
    let read = |name: &str| std::fs::read(fixtures.join(name)).unwrap();
    let controller = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = controller.local_addr().unwrap();
    let config = MutualTlsListenerConfig::new(
        address,
        read("server.crt"),
        read("server.key"),
        read("ca.crt"),
        Duration::from_secs(10),
        Duration::from_secs(1),
        2,
        ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
        ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
    )
    .unwrap();
    let auth = StaticModuleArtifactNodeAgentAuthenticator::new([(
        PeerCertificateFingerprint::parse(
            std::str::from_utf8(&read("executor.sha256"))
                .unwrap()
                .trim(),
        )
        .unwrap(),
        ModuleArtifactNodeAgentIdentity::new(node, "exec")
            .unwrap()
            .with_native_execution(),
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
            .serve_with_incoming(TcpIncoming::from(controller))
            .await
            .unwrap();
    });
    let observer = NativeReadinessObserver::connect(
        Endpoint::from_shared(format!("https://{address}")).unwrap(),
        ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(read("ca.crt")))
            .identity(Identity::from_pem(
                read("executor.crt"),
                read("executor.key"),
            )),
        node,
    )
    .await
    .unwrap();
    (observer, server)
}

struct TemporaryExchange {
    owner: Arc<ProxyOwner>,
    receipt:
        Mutex<Option<tokio::sync::oneshot::Sender<ModuleStaticNativeIngressObservationReceipt>>>,
    serving_offer: tokio::sync::Mutex<
        Option<tokio::sync::oneshot::Receiver<rustok_modules::ModuleStaticNativeServingHandoff>>,
    >,
}

#[async_trait]
impl NativeIngressExchange for TemporaryExchange {
    async fn await_publication(
        &self,
        request: rustok_modules::ModuleStaticNativeIngressRequest,
    ) -> Result<rustok_modules::ModuleStaticNativeIngressHandoff, String> {
        assert!(
            TcpStream::connect(("127.0.0.1", request.ingress_port))
                .await
                .is_err()
        );
        let mut work = self.owner.bridge.lock().unwrap();
        assert_eq!(request.traffic.boot, work.boot);
        assert_eq!(request.traffic.decision_key, work.traffic_decision_key);
        assert_eq!(request.ingress_port, work.ingress_port);
        work.expires_at = chrono::Utc::now() + chrono::Duration::seconds(4);
        assert!(work.expires_at <= request.traffic_expires_at);
        Ok(rustok_modules::ModuleStaticNativeIngressHandoff {
            request,
            publication_key: work.publication_key,
            expires_at: work.expires_at,
        })
    }

    async fn record_receipt(
        &self,
        receipt: ModuleStaticNativeIngressObservationReceipt,
    ) -> Result<(), String> {
        self.receipt
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(receipt)
            .unwrap();
        Ok(())
    }

    async fn await_serving(
        &self,
    ) -> Result<rustok_modules::ModuleStaticNativeServingHandoff, String> {
        let receiver = self.serving_offer.lock().await.take();
        match receiver {
            Some(receiver) => receiver
                .await
                .map_err(|_| "fixture serving signer stopped".into()),
            None => std::future::pending().await,
        }
    }
}

#[tokio::test]
#[ignore = "requires a disposable executor mTLS identity"]
async fn stock_successor_binds_only_after_temporary_claim_and_withdraws_on_revoke() {
    verify_stock_ingress(false).await;
}

#[tokio::test]
#[ignore = "requires a disposable executor mTLS identity"]
async fn stock_successor_renews_the_same_proxy_after_an_independent_handoff() {
    verify_stock_ingress(true).await;
}

async fn verify_stock_ingress(renewable: bool) {
    let fixtures = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
    let root = tempfile_root(if renewable {
        "successor-stock-renewal"
    } else {
        "successor-temporary-bridge"
    });
    let boot = spawn_proxy_fixture(&root, if renewable { "UVQ" } else { "UV" }).await;
    let http = boot.http.clone();
    let receipt = boot.receipt.clone();
    let backend = boot.loopback_port;
    let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let worker = Uuid::new_v4();
    let traffic = Uuid::new_v4();
    let publication = Uuid::new_v4();
    let node = Uuid::parse_str(&receipt.node_id).unwrap();
    let owner = Arc::new(ProxyOwner {
        bridge: Mutex::new(ModuleStaticNativeIngressWorkItem {
            publication_key: publication,
            dispatch_key: Uuid::nil(),
            boot: receipt.clone(),
            traffic_decision_key: traffic,
            worker_admission_key: worker,
            ingress_port: address.port(),
            backend_port: backend,
            approved_readiness_status: ModuleStaticNativeReadinessStatus::Ok,
            issued_at: chrono::Utc::now(),
            expires_at: chrono::Utc::now(),
        }),
        lease: Mutex::new(None),
        recorded: AtomicBool::new(false),
        revoked: AtomicBool::new(false),
        check_unbound_on_first_claim: true,
    });
    let (mut observer, server) = proxy_controller(&fixtures, node, owner.clone()).await;
    let (sent, received) = tokio::sync::oneshot::channel();
    let (offer, offered) = tokio::sync::oneshot::channel();
    let exchange = TemporaryExchange {
        owner: owner.clone(),
        receipt: Mutex::new(Some(sent)),
        serving_offer: tokio::sync::Mutex::new(renewable.then_some(offered)),
    };
    let worker_handoff = rustok_runtime::NativeUpdateWorkerHandoff {
        rollout_id: receipt.rollout_id,
        admission: ManagedUpdateWorkerAdmission {
            launch_dispatch: receipt.dispatch_key,
            process_id: receipt.process_id,
            admission_key: worker,
            worker_evidence_digest: format!("sha256:{}", "d".repeat(64)),
        },
        expires_unix_ms: (chrono::Utc::now() + chrono::Duration::seconds(8)).timestamp_millis(),
    };
    let lifecycle = boot.supervise_worker_traffic_with_ingress(
        std::future::ready(Ok(worker_handoff)),
        |observation| async move {
            Ok(Some(ModuleStaticNativeTrafficHandoff {
                observation,
                decision_key: traffic,
                attestation_digest: format!("sha256:{}", "e".repeat(64)),
                expires_at: chrono::Utc::now() + chrono::Duration::seconds(8),
            }))
        },
        Some(NativeSuccessorIngress {
            observer: &mut observer,
            port: address.port(),
            exchange: &exchange,
        }),
        std::future::pending(),
        Duration::from_secs(12),
    );
    let check = async {
        let proof = timeout(Duration::from_secs(8), received)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(proof.publication_key, publication);
        assert!(owner.recorded.load(Ordering::Acquire));
        assert_eq!(
            loopback_reply(&http, address.port(), "/health/ready")
                .await
                .unwrap()
                .0,
            reqwest::StatusCode::OK
        );
        let mut held = TcpStream::connect(address).await.unwrap();
        held.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut held = BufReader::new(held);
        let mut status = String::new();
        held.read_line(&mut status).await.unwrap();
        assert!(status.contains("200 OK"));
        if renewable {
            let bridge = owner.bridge.lock().unwrap().clone();
            let initial = chrono::Utc::now() + chrono::Duration::seconds(4);
            let key = Uuid::new_v4();
            *owner.lease.lock().unwrap() = Some(ModuleStaticNativeServingLease {
                lease_key: key,
                generation: 1,
                bridge: bridge.clone(),
                issued_at: chrono::Utc::now(),
                expires_at: initial,
            });
            offer
                .send(rustok_modules::ModuleStaticNativeServingHandoff {
                    receipt: proof,
                    lease_key: key,
                    initial_expires_at: initial,
                })
                .unwrap();
            // Use the already open TCP stream across both the original
            // publication and generation-one expiry. It must not see EOF.
            let goal = bridge.expires_at.max(initial);
            let until = (goal - chrono::Utc::now()).to_std().unwrap() + Duration::from_millis(250);
            let mut retained = Vec::new();
            assert!(
                timeout(until, held.read_to_end(&mut retained))
                    .await
                    .is_err()
            );
            assert!(owner.lease.lock().unwrap().as_ref().unwrap().generation > 1);
            assert_eq!(
                loopback_reply(&http, address.port(), "/health")
                    .await
                    .unwrap()
                    .0,
                reqwest::StatusCode::OK
            );
        }
        owner.revoked.store(true, Ordering::Release);
        let mut remainder = Vec::new();
        timeout(Duration::from_secs(2), held.read_to_end(&mut remainder))
            .await
            .unwrap()
            .unwrap();
    };
    let (result, ()) = tokio::join!(lifecycle, check);
    let expected = if renewable {
        rpc_error(tonic::Status::permission_denied(
            "fixture serving lease withdrawn",
        ))
    } else {
        "owner withdrew successor ingress".into()
    };
    assert!(result.unwrap_err().starts_with(&expected));
    assert!(TcpStream::connect(address).await.is_err());
    assert!(TcpStream::connect(("127.0.0.1", backend)).await.is_err());
    assert_eq!(owner.lease.lock().unwrap().is_some(), renewable);
    assert!(FirstInstallFence::acquire(&root).is_err());
    server.abort();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable executor mTLS identity"]
async fn successor_bridge_retains_listener_and_withdraws_on_serving_lease_loss() {
    let fixtures = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
    let root = tempfile_root("successor-serving-bridge");
    let mut boot = spawn_proxy_fixture(&root, "Q").await;
    let http = boot.http.clone();
    let receipt = boot.receipt.clone();
    let node = Uuid::parse_str(&receipt.node_id).unwrap();
    let port = boot.loopback_port;
    let worker = Uuid::new_v4();
    let traffic = Uuid::new_v4();
    boot.admission_attempted = true;
    boot.admitted_worker_key = Some(worker);
    boot.traffic_attempted = true;
    boot.admitted_traffic_key = Some(traffic);
    let inlet = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public = inlet.local_addr().unwrap();
    let publication = Uuid::new_v4();
    let key = Uuid::new_v4();
    let owner = Arc::new(ProxyOwner {
        bridge: Mutex::new(ModuleStaticNativeIngressWorkItem {
            publication_key: publication,
            dispatch_key: Uuid::nil(),
            boot: receipt,
            traffic_decision_key: traffic,
            worker_admission_key: worker,
            ingress_port: public.port(),
            backend_port: port,
            approved_readiness_status: ModuleStaticNativeReadinessStatus::Ok,
            issued_at: chrono::Utc::now(),
            expires_at: chrono::Utc::now() + chrono::Duration::seconds(4),
        }),
        lease: Mutex::new(None),
        recorded: AtomicBool::new(false),
        revoked: AtomicBool::new(false),
        check_unbound_on_first_claim: false,
    });
    let (mut observer, server) = proxy_controller(&fixtures, node, owner.clone()).await;
    let (ready, offered) = tokio::sync::oneshot::channel();
    let lifecycle = boot.supervise_renewable_ingress_bridge(
        &mut observer,
        inlet,
        publication,
        |proof| {
            let bridge = owner.bridge.lock().unwrap().clone();
            assert!(owner.recorded.load(Ordering::Acquire));
            assert_eq!(proof.dispatch_key, bridge.dispatch_key);
            let issued = chrono::Utc::now();
            *owner.lease.lock().unwrap() = Some(ModuleStaticNativeServingLease {
                lease_key: key,
                generation: 1,
                bridge,
                issued_at: issued,
                expires_at: issued + chrono::Duration::seconds(4),
            });
            ready.send(Instant::now()).unwrap();
            async { Ok(key) }
        },
        std::future::pending(),
    );
    let client = async {
        let start = offered.await.unwrap();
        let held = async {
            let mut stream = TcpStream::connect(public).await.unwrap();
            stream
                .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
            let mut stream = BufReader::new(stream);
            let mut status = String::new();
            stream.read_line(&mut status).await.unwrap();
            assert!(status.contains("200 OK"));
            let mut headers = String::new();
            loop {
                headers.clear();
                stream.read_line(&mut headers).await.unwrap();
                if headers == "\r\n" {
                    break;
                }
                assert!(!headers.is_empty());
            }
            let mut body = vec![0; BASIC.len()];
            stream.read_exact(&mut body).await.unwrap();
            assert_eq!(body, BASIC.as_bytes());
            stream
        };
        let mut held = timeout(Duration::from_secs(1), held).await.unwrap();
        sleep_until(start + Duration::from_millis(4500)).await;
        assert!(owner.lease.lock().unwrap().as_ref().unwrap().generation > 1);
        observe_ingress_http(&http, public.port()).await.unwrap();
        assert!(
            timeout(Duration::from_millis(50), held.read_u8())
                .await
                .is_err()
        );
        owner.revoked.store(true, Ordering::Release);
        let mut byte = [0; 1];
        assert_eq!(
            timeout(Duration::from_secs(2), held.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        // The forwarding socket itself must close, not just return HTTP 503.
        assert!(TcpStream::connect(public).await.is_err());
    };
    let (result, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(lifecycle, client)
    })
    .await
    .unwrap();
    assert_eq!(
        result.unwrap_err(),
        rpc_error(tonic::Status::permission_denied("test"))
    );
    assert!(boot.drain().await.is_err());
    assert!(FirstInstallFence::acquire(&root).is_err());
    server.abort();
    std::fs::remove_dir_all(root).unwrap();
}
