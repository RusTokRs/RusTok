//! Real worker gRPC connection and actual durable local journals. The owner
//! endpoint and OCI output are fixtures; no external registry/KMS or build.
use super::*;
use crate::native_release_fixture::{Fixture, digest};
use rustok_build::{BuildExecutionPlan, BuildRuntimeMode};
use rustok_module_build_transport::native_owner::{
    NativeBuildOwnerGrpcService, NativeBuildOwnerPort, NativeOwnerBundleConfirmation,
    NativeOwnerBundleRecheck,
};
use rustok_modules::{
    ModuleStaticDistributionBuildEvidence, NativeReleaseBundlePayload, native_release_test_roles,
};
use rustok_worker_transport::{
    MutualTlsListenerConfig, PeerCertificateFingerprint, WorkerAdmission,
};
use serde_json::json;
use std::{
    fs,
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tonic::{Status, transport::server::TcpIncoming};

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

struct Scenario {
    fixture: Fixture,
    work: NativeCandidateWorkDescriptor,
    request: NativeRemoteReleaseHandoffRequest,
    ticket: NativeOwnerBundleTicket,
}

impl Scenario {
    fn new() -> Self {
        let mut fixture = Fixture::new();
        let manifest = "schema = 2\n[modules]\n";
        fixture.receipt.inventory.identity.binding.manifest_sha256 =
            crate::job::digest_bytes(manifest.as_bytes())
                .strip_prefix("sha256:")
                .unwrap()
                .into();
        let work = NativeCandidateWorkDescriptor {
            lease: fixture.lease.clone(),
            binding: fixture.receipt.inventory.identity.binding.clone(),
            overlay_digest: fixture.receipt.inventory.identity.overlay_digest.clone(),
            manifest_toml: manifest.into(),
            execution_plan: BuildExecutionPlan {
                runtime_mode: BuildRuntimeMode::Full,
                cargo_package: "rustok-server".into(),
                cargo_profile: "release".into(),
                cargo_target: Some(fixture.receipt.authority.target.clone()),
                cargo_no_default_features: true,
                cargo_features: vec!["mod-blog".into()],
                cargo_command: "cargo build".into(),
                admin_build: None,
                storefront_build: None,
            },
        };
        work.validate().unwrap();
        let request = NativeRemoteReleaseHandoffRequest {
            server: NativeServerHandoffRequest {
                lease_request: fixture.receipt.command.lease_request.clone(),
                publication_id: fixture.receipt.command.publication_id,
                policy_revision: fixture.receipt.command.policy_revision.clone(),
            },
            release_request_id: fixture.qualification.context.idempotency_key,
            expected_worker_id: fixture.lease.worker_id,
        };
        let release = NativeOwnerReleaseRequest {
            attempt_id: fixture.qualification.attempt_id,
            build_id: fixture.lease.build_id,
            publication_id: request.server.publication_id,
            release_request_id: request.release_request_id,
            build_evidence: fixture.qualification.build_evidence.clone(),
            test_evidence: fixture.qualification.test_evidence.clone(),
        };
        let roles =
            native_release_test_roles(&work.execution_plan, &fixture.receipt.inventory).unwrap();
        let roles_digest = ModuleStaticDistributionBuildEvidence::role_set_digest(&roles).unwrap();
        let payload: NativeReleaseBundlePayload = serde_json::from_value(json!({
            "contract":"rustok.native-server.release-bundle",
            "attempt_id":release.attempt_id,
            "publication":fixture.receipt,
            "build_evidence":release.build_evidence,
            "test_evidence":release.test_evidence,
            "selected_roles":{"roles":roles,"role_set_digest":roles_digest},
            "release_policy_revision":"reviewed-release", "reviewer_identity":"fixture-owner",
            "build_inputs_digest":digest('9'), "qualification_digest":digest('0'),
        }))
        .unwrap();
        let ticket = NativeOwnerBundleTicket {
            ticket_id: Uuid::new_v4(),
            request: release,
            worker_id: work.lease.worker_id,
            lease_id: work.lease.lease_id,
            payload_digest: crate::job::digest_bytes(&payload.encode().unwrap()),
            payload,
        };
        ticket.validate_for(&ticket.request).unwrap();
        Self {
            fixture,
            work,
            request,
            ticket,
        }
    }
    fn seed_server(&self, dir: &Path) {
        let journal = Journal {
            dir: dir.to_owned(),
            request: self.request.server.clone(),
            lease: self.work.lease.clone(),
        };
        assert!(matches!(
            journal
                .open_or_reserve(self.fixture.receipt.command.attempt_id)
                .unwrap(),
            JournalState::Reserved(_)
        ));
        journal
            .store_signed(&SignedCommand {
                command: self.fixture.receipt.command.clone(),
                build_evidence: self.ticket.request.build_evidence.clone(),
                release_tests: self.ticket.request.test_evidence.clone(),
            })
            .unwrap();
    }
}

struct OwnerFixture {
    scenario: Scenario,
    peer: PeerCertificateFingerprint,
    lease: Mutex<NativeCandidateLease>,
    admits: Mutex<Vec<NativeOwnerAdmitRequest>>,
    prepared: Mutex<Option<NativeOwnerBundleTicket>>,
    prepares: AtomicUsize,
    records: AtomicUsize,
    renewals: AtomicUsize,
    rechecks: AtomicUsize,
}
impl OwnerFixture {
    fn current_ticket(&self) -> NativeOwnerBundleTicket {
        self.prepared
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| self.scenario.ticket.clone())
    }
    fn check(&self, peer: &PeerCertificateFingerprint) -> Result<(), Status> {
        if peer != &self.peer {
            return Err(Status::permission_denied("wrong fixture TLS worker"));
        }
        Ok(())
    }
}

#[async_trait]
impl NativeBuildOwnerPort for OwnerFixture {
    async fn claim(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWorkDescriptor, Status> {
        self.check(peer)?;
        if request != self.scenario.request.server.lease_request {
            return Err(Status::permission_denied("wrong assignment"));
        }
        let mut work = self.scenario.work.clone();
        work.lease = self.lease.lock().unwrap().clone();
        Ok(work)
    }
    async fn renew(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerRenewRequest,
    ) -> Result<NativeCandidateLease, Status> {
        self.check(peer)?;
        let mut lease = self.lease.lock().unwrap();
        if request.request != self.scenario.request.server.lease_request
            || request.lease_id != lease.lease_id
            || request.observed_expires_at_ms > lease.expires_at_ms
        {
            return Err(Status::permission_denied("wrong fixture lease"));
        }
        self.renewals.fetch_add(1, Ordering::SeqCst);
        lease.expires_at_ms += 1;
        Ok(lease.clone())
    }
    async fn reserve_server(
        &self,
        _: &PeerCertificateFingerprint,
        _: rustok_modules::NativeServerPublicationIntent,
    ) -> Result<rustok_modules::NativeServerPublicationConfirmation, Status> {
        Err(Status::failed_precondition(
            "fixture signed replay must never reserve again",
        ))
    }
    async fn check_server(
        &self,
        _: &PeerCertificateFingerprint,
        _: rustok_modules::NativeServerPublicationIntent,
    ) -> Result<rustok_modules::NativeServerPublicationConfirmation, Status> {
        Err(Status::failed_precondition(
            "fixture signed replay must never sign again",
        ))
    }
    async fn record_server(
        &self,
        peer: &PeerCertificateFingerprint,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, Status> {
        self.check(peer)?;
        if command != self.scenario.fixture.receipt.command {
            return Err(Status::permission_denied("wrong server command"));
        }
        self.records.fetch_add(1, Ordering::SeqCst);
        Ok(self.scenario.fixture.receipt.clone())
    }
    async fn prepare_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerReleaseRequest,
    ) -> Result<NativeOwnerBundleTicket, Status> {
        self.check(peer)?;
        let mut ticket = self.scenario.ticket.clone();
        ticket.request.attempt_id = request.attempt_id;
        if request != ticket.request || !self.admits.lock().unwrap().is_empty() {
            return Err(Status::permission_denied("wrong/already settled release"));
        }
        ticket.payload.attempt_id = request.attempt_id;
        ticket.payload_digest = crate::job::digest_bytes(&ticket.payload.encode().unwrap());
        let mut prepared = self.prepared.lock().unwrap();
        if let Some(previous) = prepared.as_ref() {
            if previous != &ticket {
                return Err(Status::failed_precondition("competing release attempt"));
            }
        } else {
            *prepared = Some(ticket.clone());
        }
        self.prepares.fetch_add(1, Ordering::SeqCst);
        Ok(ticket)
    }
    async fn recheck_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerBundleRecheck,
    ) -> Result<NativeOwnerBundleConfirmation, Status> {
        self.check(peer)?;
        if request != self.current_ticket().recheck_request()
            || !self.admits.lock().unwrap().is_empty()
        {
            return Err(Status::permission_denied("wrong/already settled ticket"));
        }
        self.rechecks.fetch_add(1, Ordering::SeqCst);
        Ok(NativeOwnerBundleConfirmation {
            ticket_id: request.ticket_id,
            payload_digest: request.payload_digest,
        })
    }
    async fn admit_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerAdmitRequest,
    ) -> Result<NativeOwnerAdmissionReceipt, Status> {
        self.check(peer)?;
        let ticket = self.current_ticket();
        if request.request != ticket.request || request.bundle != self.scenario.fixture.bundle {
            return Err(Status::permission_denied("wrong signed intent"));
        }
        let mut commands = self.admits.lock().unwrap();
        commands.push(request.clone());
        if commands.len() == 1 {
            // Simulate a committed owner response lost over actual gRPC.
            return Err(Status::unavailable("fixture dropped committed response"));
        }
        assert_eq!(commands[0], request);
        Ok(NativeOwnerAdmissionReceipt {
            request: request.request,
            bundle: request.bundle,
            bundle_payload: ticket.payload,
            payload_digest: ticket.payload_digest,
        })
    }
}

struct TlsMaterial {
    certs: tempfile::TempDir,
    endpoint: String,
}

#[cfg(target_os = "linux")]
async fn tls_owner(
    scenario: Scenario,
) -> (
    GrpcNativeBuildOwner,
    Arc<OwnerFixture>,
    tokio::task::JoinHandle<()>,
    TlsMaterial,
) {
    let certs = private_dir();
    let openssl = |args: &[&str]| {
        let out = Command::new("openssl")
            .current_dir(certs.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "openssl fixture: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    openssl(&[
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "2",
        "-subj",
        "/CN=worker-fixture-ca",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
    ]);
    for name in ["server", "worker"] {
        let key = format!("{name}.key");
        let csr = format!("{name}.csr");
        let pem = format!("{name}.pem");
        let ext = format!("{name}.ext");
        let cn = format!("/CN={name}");
        openssl(&[
            "req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", &cn, "-keyout", &key, "-out",
            &csr,
        ]);
        fs::write(certs.path().join(&ext), if name=="server" {
            "basicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n"
        } else { "basicConstraints=CA:FALSE\nextendedKeyUsage=clientAuth\n" }).unwrap();
        openssl(&[
            "x509",
            "-req",
            "-in",
            &csr,
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-days",
            "2",
            "-sha256",
            "-extfile",
            &ext,
            "-out",
            &pem,
        ]);
    }
    let peer = PeerCertificateFingerprint::parse(crate::job::digest_bytes(&openssl(&[
        "x509",
        "-in",
        "worker.pem",
        "-outform",
        "DER",
    ])))
    .unwrap();
    let read = |name: &str| fs::read(certs.path().join(name)).unwrap();
    let owner = Arc::new(OwnerFixture {
        lease: Mutex::new(scenario.work.lease.clone()),
        scenario,
        peer,
        admits: Mutex::new(Vec::new()),
        prepared: Mutex::new(None),
        prepares: AtomicUsize::new(0),
        records: AtomicUsize::new(0),
        renewals: AtomicUsize::new(0),
        rechecks: AtomicUsize::new(0),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let max = rustok_module_build_transport::native_owner::NATIVE_OWNER_MAX_MESSAGE_BYTES;
    let config = MutualTlsListenerConfig::new(
        addr,
        read("server.pem"),
        read("server.key"),
        read("ca.pem"),
        Duration::from_secs(20),
        Duration::from_secs(5),
        2,
        max,
        max,
    )
    .unwrap();
    let service = NativeBuildOwnerGrpcService::new(
        owner.clone(),
        WorkerAdmission::new(1, Duration::from_secs(5)).unwrap(),
        WorkerAdmission::new(1, Duration::from_secs(5)).unwrap(),
    )
    .into_tonic_service();
    let mut server = config.server().unwrap();
    let task = tokio::spawn(async move {
        server
            .add_service(service)
            .serve_with_incoming(TcpIncoming::from(listener))
            .await
            .unwrap();
    });
    let tls = MutualTlsClientConfig::new(
        read("worker.pem"),
        read("worker.key"),
        read("ca.pem"),
        "localhost",
    )
    .unwrap();
    let client = GrpcNativeBuildOwner::connect_with_tls(
        Endpoint::from_shared(format!("https://{addr}")).unwrap(),
        &tls,
        Duration::from_secs(10),
    )
    .await
    .unwrap();
    (
        client,
        owner,
        task,
        TlsMaterial {
            certs,
            endpoint: format!("https://{addr}"),
        },
    )
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn native_remote_real_mtls_replays_journal_without_signing_after_lost_admission() {
    let dir = private_dir();
    let scenario = Scenario::new();
    scenario.seed_server(dir.path());
    let request = scenario.request.clone();
    let (client, owner, server_task, _material) = tls_owner(scenario).await;
    let config = crate::contract_tests::sample_job_config();
    let handoff = NativeServerHandoff {
        job_dir: dir.path(),
        config: &config,
        admin_tools: None,
    };
    let mut wrong = request.clone();
    wrong.expected_worker_id = Uuid::new_v4();
    assert!(matches!(
        handoff.run_remote_release(wrong, &client).await,
        Err(NativeServerHandoffError::InvalidAttempt)
    ));
    assert_eq!(owner.records.load(Ordering::SeqCst), 0);
    let (server, lease) = handoff
        .run_server(
            request.server.clone(),
            &client,
            Some(request.expected_worker_id),
        )
        .await
        .unwrap();
    let bundle = owner.scenario.fixture.bundle.clone();
    let client_ref = &client;
    let first = handoff
        .drive_remote_bundle(
            request.clone(),
            server,
            lease,
            &client,
            |ticket| async move {
                client_ref.recheck_bundle(&ticket).await?;
                // Synthetic OCI output only, exact ticket is checked over real TLS.
                Ok(bundle)
            },
        )
        .await;
    assert!(
        matches!(first, Err(NativeServerHandoffError::RemoteOwner(ref status)) if status.code() == tonic::Code::Unavailable)
    );
    let recovered = handoff
        .run_remote_release(request.clone(), &client)
        .await
        .unwrap();
    assert_eq!(recovered.bundle, owner.scenario.fixture.bundle);
    assert_eq!(
        recovered.payload_digest,
        owner.current_ticket().payload_digest
    );
    assert_eq!(owner.prepares.load(Ordering::SeqCst), 1);
    assert_eq!(owner.rechecks.load(Ordering::SeqCst), 1);
    assert_eq!(owner.records.load(Ordering::SeqCst), 2);
    assert!(owner.renewals.load(Ordering::SeqCst) >= 6);
    let commands = owner.admits.lock().unwrap();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0], commands[1]);
    drop(commands);
    assert!(!dir.path().join("native-candidate-workspace").exists());
    let mut wrong = request;
    wrong.release_request_id = Uuid::new_v4();
    assert!(handoff.run_remote_release(wrong, &client).await.is_err());
    assert_eq!(owner.prepares.load(Ordering::SeqCst), 1);
    server_task.abort();
}

#[test]
fn native_remote_launcher_rejects_plaintext_and_injected_actor_or_changed_digest() {
    let dir = private_dir();
    let fixture = Scenario::new();
    let path = dir.path().join("config.json");
    let mut doc = json!({
        "contract":"rustok.native-worker.launch",
        "endpoint":"https://owner.fixture.invalid:443", "rpc_timeout_seconds":30,
        "attempt_dir":dir.path(), "job_config":{"path":dir.path().join("job.json"),"digest":digest('1')},
        "request":fixture.request,
    });
    let load = |json: &serde_json::Value| {
        let bytes = serde_json::to_vec(json).unwrap();
        fs::write(&path, &bytes).unwrap();
        NativeRemoteLauncherConfig::load(&path, &crate::job::digest_bytes(&bytes))
    };
    assert!(load(&doc).is_ok());
    assert!(NativeRemoteLauncherConfig::load(&path, &digest('0')).is_err());
    doc["endpoint"] = json!("http://owner.fixture.invalid:80");
    assert!(load(&doc).is_err());
    doc["endpoint"] = json!("https://owner.fixture.invalid:443");
    doc["request"]["actor_id"] = json!(Uuid::new_v4());
    assert!(load(&doc).is_err());
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn native_remote_incomplete_bundle_intent_never_signs_again() {
    let dir = private_dir();
    let scenario = Scenario::new();
    scenario.seed_server(dir.path());
    let request = scenario.request.clone();
    let (client, owner, task, _material) = tls_owner(scenario).await;
    let config = crate::contract_tests::sample_job_config();
    let handoff = NativeServerHandoff {
        job_dir: dir.path(),
        config: &config,
        admin_tools: None,
    };
    let (server, lease) = handoff
        .run_server(
            request.server.clone(),
            &client,
            Some(request.expected_worker_id),
        )
        .await
        .unwrap();
    let client_ref = &client;
    let first = handoff
        .drive_remote_bundle(
            request.clone(),
            server,
            lease,
            &client,
            |ticket| async move {
                client_ref.recheck_bundle(&ticket).await?;
                Err(NativeServerHandoffError::Publisher(
                    StaticDistributionPublisherError::Publication(
                        "fixture lost signing result".into(),
                    ),
                ))
            },
        )
        .await;
    assert!(first.is_err());
    assert!(matches!(
        handoff.run_remote_release(request, &client).await,
        Err(NativeServerHandoffError::UnsettledAttempt)
    ));
    assert_eq!(owner.prepares.load(Ordering::SeqCst), 1);
    assert_eq!(owner.rechecks.load(Ordering::SeqCst), 1);
    assert!(owner.admits.lock().unwrap().is_empty());
    task.abort();
}

#[tokio::test]
async fn native_remote_bundle_rival_directory_refused_before_second_publisher() {
    let first_dir = private_dir();
    let rival_dir = private_dir();
    let scenario = Scenario::new();
    scenario.seed_server(first_dir.path());
    scenario.seed_server(rival_dir.path());
    let request = scenario.request.clone();
    let (client, owner, task, _material) = tls_owner(scenario).await;
    let config = crate::contract_tests::sample_job_config();
    let first = NativeServerHandoff {
        job_dir: first_dir.path(),
        config: &config,
        admin_tools: None,
    };
    let (receipt, lease) = first
        .run_server(
            request.server.clone(),
            &client,
            Some(request.expected_worker_id),
        )
        .await
        .unwrap();
    let client_ref = &client;
    let failed = first
        .drive_remote_bundle(
            request.clone(),
            receipt,
            lease,
            &client,
            |ticket| async move {
                client_ref.recheck_bundle(&ticket).await?;
                Err(NativeServerHandoffError::InvalidAttempt)
            },
        )
        .await;
    assert!(failed.is_err());
    assert_eq!(owner.prepares.load(Ordering::SeqCst), 1);
    let rival = NativeServerHandoff {
        job_dir: rival_dir.path(),
        config: &config,
        admin_tools: None,
    };
    let (receipt, lease) = rival
        .run_server(
            request.server.clone(),
            &client,
            Some(request.expected_worker_id),
        )
        .await
        .unwrap();
    let refused = rival
        .drive_remote_bundle(request, receipt, lease, &client, |_| async {
            panic!("a different journal may not enter the publisher")
        })
        .await;
    assert!(
        matches!(refused, Err(NativeServerHandoffError::RemoteOwner(ref status)) if status.code()==tonic::Code::FailedPrecondition)
    );
    assert_eq!(owner.prepares.load(Ordering::SeqCst), 1);
    assert_eq!(owner.rechecks.load(Ordering::SeqCst), 1);
    assert!(
        !rival_dir
            .path()
            .join("native-release-bundle-attempt.json")
            .exists()
    );
    task.abort();
}

#[tokio::test]
async fn native_remote_refuses_valid_ticket_for_changed_server_receipt_before_signing() {
    let dir = private_dir();
    let mut scenario = Scenario::new();
    scenario.seed_server(dir.path());
    // A structurally valid ticket with a newly hashed payload, but not the
    // independently receipted server from the worker's exact signed intent.
    scenario
        .ticket
        .payload
        .publication
        .authority
        .publisher_config_digest = digest('0');
    scenario.ticket.payload_digest =
        crate::job::digest_bytes(&scenario.ticket.payload.encode().unwrap());
    scenario
        .ticket
        .validate_for(&scenario.ticket.request)
        .unwrap();
    let request = scenario.request.clone();
    let (client, owner, task, _material) = tls_owner(scenario).await;
    let config = crate::contract_tests::sample_job_config();
    let handoff = NativeServerHandoff {
        job_dir: dir.path(),
        config: &config,
        admin_tools: None,
    };
    assert!(matches!(
        handoff.run_remote_release(request, &client).await,
        Err(NativeServerHandoffError::InvalidAttempt)
    ));
    assert_eq!(owner.prepares.load(Ordering::SeqCst), 1);
    assert_eq!(owner.rechecks.load(Ordering::SeqCst), 0);
    assert!(owner.admits.lock().unwrap().is_empty());
    assert!(
        !dir.path()
            .join("native-release-bundle-attempt.json")
            .exists()
    );
    task.abort();
}

/// The ignored test is the explicit executable-level profile. It needs a
/// separately built binary, rather than falling back to an in-process call.
#[tokio::test]
#[ignore = "requires RUSTOK_NATIVE_TEST_EXECUTABLE pointing to the built launcher"]
async fn native_remote_launcher_process_replays_without_local_build_tools() {
    let executable = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_TEST_EXECUTABLE").unwrap());
    assert!(executable.is_absolute() && executable.is_file());
    let attempt = private_dir();
    let configs = private_dir();
    let scenario = Scenario::new();
    scenario.seed_server(attempt.path());
    let journal = ReleaseJournal::new_remote(
        attempt.path().to_owned(),
        scenario.fixture.receipt.clone(),
        scenario.ticket.request.clone(),
        &scenario.work.lease,
    )
    .unwrap();
    journal.reserve(&scenario.ticket.payload_digest).unwrap();
    journal
        .store_signed(
            NativeOwnerAdmitRequest {
                request: scenario.ticket.request.clone(),
                bundle: scenario.fixture.bundle.clone(),
            },
            scenario.ticket.payload_digest.clone(),
        )
        .unwrap();

    let request = scenario.request.clone();
    let (_client, owner, task, tls) = tls_owner(scenario).await;
    let mut job = crate::contract_tests::sample_job_config();
    job.cas_root = configs.path().join("missing-cas");
    job.cargo_path = configs.path().join("missing-cargo");
    job.rustc_path = configs.path().join("missing-rustc");
    job.publisher_config_path = configs.path().join("missing-publisher-config");
    let job_json = serde_json::to_vec(&job).unwrap();
    let job_path = configs.path().join("job.json");
    fs::write(&job_path, &job_json).unwrap();
    let launcher = serde_json::to_vec(&json!({
        "contract":"rustok.native-worker.launch","endpoint":tls.endpoint,"rpc_timeout_seconds":15,
        "attempt_dir":attempt.path(),"job_config":{"path":job_path,"digest":crate::job::digest_bytes(&job_json)},
        "request":request,
    })).unwrap();
    let config = configs.path().join("launcher.json");
    fs::write(&config, &launcher).unwrap();
    let output = || {
        let mut command = tokio::process::Command::new(&executable);
        command
            .arg("--config")
            .arg(&config)
            .arg("--config-digest")
            .arg(crate::job::digest_bytes(&launcher))
            .env_clear()
            .env(
                "RUSTOK_NATIVE_OWNER_CLIENT_CERT_PEM",
                tls.certs.path().join("worker.pem"),
            )
            .env(
                "RUSTOK_NATIVE_OWNER_CLIENT_KEY_PEM",
                tls.certs.path().join("worker.key"),
            )
            .env(
                "RUSTOK_NATIVE_OWNER_SERVER_CA_PEM",
                tls.certs.path().join("ca.pem"),
            )
            .env("RUSTOK_NATIVE_OWNER_SERVER_DOMAIN", "localhost")
            .kill_on_drop(true);
        async move {
            tokio::time::timeout(Duration::from_secs(20), command.output())
                .await
                .unwrap()
                .unwrap()
        }
    };
    let first = output().await;
    assert!(!first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains("fixture dropped committed response"));
    let replay = output().await;
    assert!(
        replay.status.success(),
        "external launcher: {}",
        String::from_utf8_lossy(&replay.stderr)
    );
    let receipt: NativeOwnerAdmissionReceipt = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(receipt.bundle, owner.scenario.fixture.bundle);
    assert_eq!(receipt.payload_digest, owner.scenario.ticket.payload_digest);
    assert_eq!(owner.prepares.load(Ordering::SeqCst), 0);
    assert_eq!(owner.rechecks.load(Ordering::SeqCst), 0);
    assert_eq!(owner.records.load(Ordering::SeqCst), 2);
    let commands = owner.admits.lock().unwrap();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0], commands[1]);
    assert!(!attempt.path().join("native-candidate-workspace").exists());
    task.abort();
}
