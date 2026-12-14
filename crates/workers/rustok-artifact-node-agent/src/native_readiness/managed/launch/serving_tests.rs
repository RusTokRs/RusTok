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
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::sleep_until,
};
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity, server::TcpIncoming};

const BACKEND_PORT: &str = "RUSTOK_TEST_SUCCESSOR_PROXY_PORT";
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
    let pipe = tokio::task::spawn_blocking(|| {
        let mut input = std::io::stdin().lock();
        let mut frame = Vec::new();
        let mut out = std::io::stdout().lock();
        out.write_all(b"fixture-bound\n").unwrap();
        out.flush().unwrap();
        input.read_until(b'\n', &mut frame).unwrap();
        assert_eq!(frame.first(), Some(&b'Q'));
        out.write_all(&frame).unwrap();
        out.flush().unwrap();
        frame.clear();
        assert_eq!(input.read_until(b'\n', &mut frame).unwrap(), 0);
    });
    tokio::pin!(pipe);
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            done = &mut pipe => { done.unwrap(); break; }
            _ = sessions.join_next(), if !sessions.is_empty() => {}
            socket = listener.accept() => {
                sessions.spawn(async move {
                    let mut socket = BufReader::new(socket.unwrap().0);
                    let mut line = String::new();
                    socket.read_line(&mut line).await.unwrap();
                    let request = line.clone();
                    while !line.is_empty() && line != "\r\n" {
                        line.clear();
                        socket.read_line(&mut line).await.unwrap();
                    }
                    let payload = if request.starts_with("GET /health/ready ") { READY }
                        else if request.starts_with("GET /health ") { BASIC }
                        else { return };
                    // This extra connection deliberately stays open after the
                    // HTTP checks, so the parent can verify withdrawal by EOF.
                    if socket.get_mut().write_all(format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{payload}",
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
}

#[async_trait]
impl ModuleStaticDistributionAgentPort for ProxyOwner {
    async fn claim_native_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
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

#[tokio::test]
#[ignore = "requires a disposable executor mTLS identity"]
async fn successor_bridge_retains_listener_and_withdraws_on_serving_lease_loss() {
    let fixtures = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR").unwrap());
    let read = |name: &str| std::fs::read(fixtures.join(name)).unwrap();
    let root = fixtures.join("successor-serving-bridge");
    std::fs::create_dir(&root).unwrap();
    let snapshot = snapshot(&root);
    let mut fence = FirstInstallFence::acquire(&root).unwrap();
    let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = backend.local_addr().unwrap().port();
    drop(backend);
    let mut child = crate::native_process::command(&snapshot)
        .unwrap()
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
    let mut output = BufReader::new(child.stdout.take().unwrap());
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
    let worker = Uuid::new_v4();
    let traffic = Uuid::new_v4();
    let mut boot = ManagedSuccessorBoot {
        child,
        snapshot,
        fence,
        receipt: receipt.clone(),
        output,
        admission_attempted: true,
        admitted_worker_key: Some(worker),
        traffic_attempted: true,
        admitted_traffic_key: Some(traffic),
        ingress_attempted: false,
        serving_attempted: false,
        loopback_port: port,
        http: http.clone(),
    };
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
    });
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
    let mut observer = NativeReadinessObserver::connect(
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
    boot.drain().await.unwrap();
    server.abort();
}
