use std::{
    collections::BTreeMap,
    error::Error,
    fs::{self, File},
    io::{self, Read, Write},
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use rustok_artifact_node_agent::{
    NativeReadinessObserver, NativeRolePreparer, NativeServingHandoff, NativeServingObservation,
    NativeServingStatus,
};
use rustok_artifact_node_transport::{
    ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, ModuleArtifactNodeAgentIdentity,
    NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION, NativeDistributionAgentGrpcService,
    StaticModuleArtifactNodeAgentAuthenticator,
    proto::{
        ClaimAssignmentRequest, claim_assignment_response,
        native_distribution_agent_service_client::NativeDistributionAgentServiceClient,
    },
};
use rustok_modules::{
    ModuleReconciliationPhase, ModuleStaticDistributionAgentPort,
    ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionAssignmentWorkItem,
};
use rustok_runtime::{
    InstanceLayout, InstancePlacement, RoleMaterializationRequest, materialize_role,
    prepare_instance_layout, snapshot_native_role_for_probe,
};
use rustok_worker_transport::{
    MutualTlsListenerConfig, PeerCertificateFingerprint, WorkerAdmission,
};
use sha2::{Digest, Sha256};
use tokio::{
    net::TcpListener,
    process::Command,
    time::{Instant, sleep, timeout},
};
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity, server::TcpIncoming};
use uuid::Uuid;

pub(super) struct Fixture {
    tls_dir: PathBuf,
    executable: PathBuf,
    pub(super) digest: String,
}

impl Fixture {
    pub(super) fn from_env() -> Result<Self, Box<dyn Error>> {
        Self::from_executable(std::env::current_exe()?)
    }

    pub(super) fn from_executable(executable: PathBuf) -> Result<Self, Box<dyn Error>> {
        let dir = std::env::var("RUSTOK_NATIVE_AGENT_TEST_TLS_DIR")?;
        let mut digest = Sha256::new();
        let mut binary = File::open(&executable)?;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = binary.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        Ok(Self {
            tls_dir: dir.into(),
            executable,
            digest: format!("sha256:{}", hex::encode(digest.finalize())),
        })
    }

    pub(super) async fn verify(
        &self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        rollout_id: Uuid,
    ) -> Result<(Uuid, ModuleStaticDistributionAssignmentReportReceipt), Box<dyn Error>> {
        self.with_controller(owner, |endpoint, tls, node| async move {
            let mut control = NativeDistributionAgentServiceClient::new(
                endpoint.clone().tls_config(tls.clone())?.connect().await?,
            );
            let claimed = control
                .claim_assignment(ClaimAssignmentRequest {
                    protocol_revision: NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
                })
                .await?
                .into_inner();
            let Some(claim_assignment_response::Result::WorkItemJson(bytes)) = claimed.result
            else {
                return Err("no Prepared assignment from PostgreSQL".into());
            };
            let work =
                serde_json::from_slice::<ModuleStaticDistributionAssignmentWorkItem>(&bytes)?;
            assert_eq!(work.rollout.rollout_id, rollout_id);
            assert_eq!(work.assignment.phase, ModuleReconciliationPhase::Prepared);
            let tmp = tempfile::tempdir()?;
            let layout = InstanceLayout::resolve(
                InstancePlacement::new(tmp.path().join("instance").display().to_string()),
                tmp.path(),
            )?;
            prepare_instance_layout(&layout)?;
            let staged = layout.deployment_cache_entry(&self.digest)?;
            fs::create_dir_all(staged.parent().ok_or("missing staged parent")?)?;
            fs::copy(&self.executable, staged)?;
            let request = RoleMaterializationRequest {
                operation_id: rollout_id,
                role: work.assignment.role.as_str().into(),
                bundle_digest: work.rollout.bundle_root_digest.clone(),
                artifact_digest: self.digest.clone(),
            };
            materialize_role(&layout, request.clone())?;
            let snapshot = snapshot_native_role_for_probe(&layout, &request)?;
            let port_file = tmp.path().join("port");
            let status_file = tmp.path().join("status");
            fs::write(&status_file, b"degraded")?;
            let mut child = Command::new(snapshot.executable())
                .args(["--ignored", "--exact", "native_handoff::serve_fixture"])
                .env_clear()
                .env("RUSTOK_TEST_NATIVE_PORT_FILE", &port_file)
                .env("RUSTOK_TEST_NATIVE_STATUS_FILE", &status_file)
                .current_dir(snapshot.working_directory())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            let deadline = Instant::now() + Duration::from_secs(10);
            let port = loop {
                if let Ok(text) = fs::read_to_string(&port_file)
                    && let Ok(port) = text.parse()
                {
                    break port;
                }
                if child.try_wait()?.is_some() || Instant::now() >= deadline {
                    return Err("native readiness fixture did not bind".into());
                }
                sleep(Duration::from_millis(20)).await;
            };
            let mut observer = NativeReadinessObserver::connect(endpoint, tls, node).await?;
            for (status, expected) in [
                ("degraded", NativeServingStatus::Degraded),
                ("unhealthy", NativeServingStatus::Unhealthy),
            ] {
                fs::write(&status_file, status)?;
                let not_ready = observer
                    .observe_and_report_healthy(&work, &snapshot, &mut child, port)
                    .await?;
                assert!(matches!(not_ready, NativeServingHandoff::NotReady(value)
                    if value.status == expected));
            }
            fs::write(&status_file, b"ok")?;
            let NativeServingHandoff::Recorded(receipt) = observer
                .observe_and_report_healthy(&work, &snapshot, &mut child, port)
                .await?
            else {
                return Err("explicit readiness did not produce an owner receipt".into());
            };
            assert!(receipt.created);
            assert_eq!(receipt.phase, ModuleReconciliationPhase::Healthy);
            // A successful owner report consumes the exact claim.
            assert!(
                observer
                    .observe_and_report_healthy(&work, &snapshot, &mut child, port)
                    .await
                    .is_err()
            );
            child.kill().await?;
            Ok((work.claim_id, receipt))
        })
        .await
    }

    pub(super) async fn verify_wrong_database_rejected(
        &self,
        layout: &InstanceLayout,
        environment: &BTreeMap<String, String>,
        wrong_database: &str,
        release_id: Uuid,
        node_id: Uuid,
    ) -> Result<(), Box<dyn Error>> {
        let reserve = TcpListener::bind("127.0.0.1:0").await?;
        let port = reserve.local_addr()?.port();
        let mut child = Command::new(&self.executable)
            .arg("native-managed")
            .env_clear()
            .envs(environment)
            .env("RUSTOK_INSTANCE_ROOT", layout.root())
            .env("RUSTOK_ARTIFACT_NODE_ID", node_id.to_string())
            .env("RUSTOK_CORE_INSTALL_RELEASE_ID", release_id.to_string())
            .env("DATABASE_URL", wrong_database)
            .env("DATABASE_AUTO_MIGRATE", "false")
            .env("RUSTOK_BINDING", "127.0.0.1")
            .env("RUSTOK_PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .stdin(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let control = child
            .stdin
            .take()
            .ok_or("managed Core control pipe missing")?;
        let output = timeout(Duration::from_secs(20), child.wait_with_output()).await??;
        drop(control);
        assert!(!output.status.success());
        let message = String::from_utf8(output.stderr)?;
        if !message
            .contains("connected to a different PostgreSQL database than the signed preparation")
        {
            return Err(
                "negative launch was not rejected by the signed database identity gate".into(),
            );
        }
        Ok(())
    }

    pub(super) async fn verify_managed(
        &self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        rollout_id: Uuid,
        layout: InstanceLayout,
        environment: &BTreeMap<String, String>,
        while_owned: impl std::future::Future<Output = Result<(), Box<dyn Error>>>,
    ) -> Result<NativeServingObservation, Box<dyn Error>> {
        self.with_controller(owner, |endpoint, tls, node| async move {
            prepare_instance_layout(&layout)?;
            let staged = layout.deployment_cache_entry(&self.digest)?;
            fs::create_dir_all(staged.parent().ok_or("missing staged parent")?)?;
            fs::copy(&self.executable, staged)?;
            let mut preparer =
                NativeRolePreparer::connect(endpoint.clone(), tls.clone(), node, layout.clone())
                    .await?;
            let receipt = preparer
                .prepare_next()
                .await?
                .ok_or("owner has no first-install preparation")?;
            assert_eq!(receipt.rollout_id, rollout_id);
            assert_eq!(receipt.phase, ModuleReconciliationPhase::Prepared);

            let reserve = TcpListener::bind("127.0.0.1:0").await?;
            let port = reserve.local_addr()?.port();
            drop(reserve);
            let mut observer = NativeReadinessObserver::connect(endpoint, tls, node).await?;
            let mut serving = observer
                .start_managed_first_install(rollout_id, &layout, port, environment)
                .await?;
            let observed = serving.observation().clone();
            assert_eq!(observed.status, NativeServingStatus::Ok);
            let competing = observer
                .start_managed_first_install(rollout_id, &layout, port, environment)
                .await;
            assert!(matches!(competing, Err(message) if message.contains("launch already held")));
            let NativeServingHandoff::Recorded(healthy) =
                serving.report_healthy(&mut observer).await?
            else {
                return Err("live Core did not durably acknowledge Healthy".into());
            };
            assert!(healthy.created);
            assert_eq!(healthy.phase, ModuleReconciliationPhase::Healthy);
            assert_eq!(healthy.rollout_id, rollout_id);

            let result = while_owned.await;
            let socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            drop(socket);
            serving.drain().await?;
            assert!(!layout.run().join("native-first-install.lock").exists());
            let _reaped = TcpListener::bind(("127.0.0.1", port)).await?;
            result?;
            Ok(observed)
        })
        .await
    }

    async fn with_controller<'a, T, F, Fut>(
        &'a self,
        owner: impl ModuleStaticDistributionAgentPort + 'static,
        run: F,
    ) -> Result<T, Box<dyn Error>>
    where
        F: FnOnce(Endpoint, ClientTlsConfig, Uuid) -> Fut,
        Fut: std::future::Future<Output = Result<T, Box<dyn Error>>>,
    {
        let node = Uuid::parse_str(super::FIXTURE_NODE)?;
        let read = |name: &str| fs::read(self.tls_dir.join(name));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let config = MutualTlsListenerConfig::new(
            address,
            read("server.crt")?,
            read("server.key")?,
            read("ca.crt")?,
            Duration::from_secs(10),
            Duration::from_secs(1),
            4,
            ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
            ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE,
        )?;
        let tls = ClientTlsConfig::new()
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(read("ca.crt")?))
            .identity(Identity::from_pem(
                read("executor.crt")?,
                read("executor.key")?,
            ));
        let endpoint = Endpoint::from_shared(format!("https://{address}"))?
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(5));
        let fingerprint = String::from_utf8(read("executor.sha256")?)?;
        let auth = StaticModuleArtifactNodeAgentAuthenticator::new([(
            PeerCertificateFingerprint::parse(fingerprint.trim())?,
            ModuleArtifactNodeAgentIdentity::new(node, "installer-fixture")?
                .with_native_execution(),
        )])?;
        let service = NativeDistributionAgentGrpcService::new(
            Arc::new(owner),
            auth,
            WorkerAdmission::from_listener(&config)?,
        )
        .into_tonic_service(config.max_message_size);
        let server = config.server()?.add_service(service);
        let (shutdown, stopping) = tokio::sync::oneshot::channel::<()>();
        let mut task = tokio::spawn(server.serve_with_incoming_shutdown(
            TcpIncoming::from(listener),
            async {
                let _ = stopping.await;
            },
        ));

        let result = run(endpoint, tls, node).await;
        drop(shutdown);
        match timeout(Duration::from_secs(5), &mut task).await {
            Ok(done) => done??,
            Err(error) => {
                task.abort();
                return Err(error.into());
            }
        }
        result
    }
}

// Executed as a child of the integration test from the private verified copy.
// This only models aggregate HTTP readiness; it is not a Core process.
#[test]
#[ignore = "child process of the disposable native handoff fixture"]
fn serve_fixture() -> io::Result<()> {
    let Some(port_file) = std::env::var_os("RUSTOK_TEST_NATIVE_PORT_FILE") else {
        return Ok(());
    };
    let status_file = std::env::var_os("RUSTOK_TEST_NATIVE_STATUS_FILE")
        .ok_or_else(|| io::Error::other("missing readiness status file"))?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    fs::write(port_file, listener.local_addr()?.port().to_string())?;
    for stream in listener.incoming() {
        let mut stream = stream?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        // Consume headers, bounded, before closing the connection.
        let mut request = Vec::new();
        let mut byte = [0_u8; 1];
        while request.len() < 4096 && !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            request.push(byte[0]);
        }
        if !request.starts_with(b"GET /health/ready HTTP/1.1\r\n") {
            return Err(io::Error::other("unexpected readiness request"));
        }
        let status = fs::read_to_string(&status_file)?;
        let code = if status == "unhealthy" {
            "503 Service Unavailable"
        } else {
            "200 OK"
        };
        let body = format!(r#"{{"status":"{status}"}}"#);
        write!(
            stream,
            "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
    }
    Ok(())
}
