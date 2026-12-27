//! Mounted platform-built owner publication. The isolated test environment supplies
//! a local supervisor and a verified, unpublished SDK candidate; it is not
//! evidence that a deployed gVisor/Kata provider or crates.io release is approved.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[path = "support/published_lifecycle.rs"]
mod published_lifecycle;

use rustok_module_build_transport::GrpcModuleBuildWorker;
use rustok_modules::{
    MODULE_ARTIFACT_SOURCE_MANIFEST_FILE, MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE,
    MODULE_BUILD_RUNTIME_ABI, MODULE_PUBLISH_BUNDLE_CONTENT_TYPE,
    ModuleAuthorSignatureEvidenceCommand, ModuleAuthoringBuildCommand, ModuleAuthoringBuildControl,
    ModuleAuthoringPublishCommand, ModuleAuthoringSourceArchiveBuilder, ModuleBuildExecutionFence,
    ModuleBuildOutcome, ModuleBuildProtocolError, ModuleBuildRequest, ModuleBuildResult,
    ModuleBuildScenario, ModuleBuildWorker, ModuleCommandContext, ModuleControlPlane,
    ModuleGovernanceActorContext, ModuleGovernancePublishRequestStatusSnapshot,
    ModuleMarketplaceArtifactOrigin, ModuleMarketplaceEvidenceKind, ModuleMarketplaceRuntimeKind,
    ModulePublicationArtifactOrigin, ModulePublishArtifactAttachCommand, ModulePublishBundleFiles,
    ModulePublishPlatformBuildStageCommand, ModulePublishRequestCreateCommand,
    ModulePublishRequestPublicationCommand, ModuleValidationJobEnqueueCommand,
    OciArtifactReference, SeaOrmModuleAuthoringBuildService, SeaOrmModuleBuildService,
    SeaOrmModuleGovernanceService, build_module_publish_bundle,
};
use rustok_sandbox::{
    ExecutionPhase, LocalSandboxHarness, LocalSandboxScenario, LocalSandboxScenarioOutcome,
    SandboxContext, SandboxExecutorKind, SandboxPayload, SandboxRequest, SandboxSubject,
};
use rustok_storage::{StorageConfig, StorageRuntime};
use rustok_worker_transport::MutualTlsClientConfig;
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tonic::transport::Endpoint;
use uuid::Uuid;

const SLUG: &str = "owner_platform_module";
const VERSIONS: [&str; 2] = ["1.0.0", "2.0.0"];
const SCENARIO: &str = "tests/sandbox-scenario.json";

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn principal(actor: Uuid) -> Value {
    json!({"kind":"user","id":actor})
}

fn context(actor_id: Uuid, tenant_id: Option<Uuid>) -> ModuleCommandContext {
    let id = Uuid::new_v4();
    ModuleCommandContext {
        actor_id,
        tenant_id,
        trace_id: format!("test:platform-publication:{id}"),
        correlation_id: id,
        idempotency_key: id,
    }
}

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap())
}

#[test]
#[ignore = "called by the disposable fixture before any provider credentials are issued"]
fn prepare_platform_source() {
    let source = env_path("RUSTOK_PLATFORM_FIXTURE_SOURCE");
    let version = std::env::var("RUSTOK_PLATFORM_FIXTURE_VERSION").unwrap();
    assert!(VERSIONS.contains(&version.as_str()));
    let rendered = rustok_module_template::render(&rustok_module_template::ModuleTemplateInput {
        slug: SLUG.into(),
        version: version.clone(),
        display_name: "Owner Platform Fixture".into(),
    })
    .unwrap();
    // Extend the generated example with a test-author-owned, capability-free
    // readiness contract. Keep its existing brokered command and build scenario.
    let schema = json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object"});
    let schema_digest = rustok_modules::canonical_schema_digest(&schema);
    fs::create_dir(&source).unwrap();
    for file in rendered.files() {
        let path = source.join(file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let contents = match file.path {
            MODULE_ARTIFACT_SOURCE_MANIFEST_FILE => {
                let mut manifest: Value = serde_json::from_slice(&file.contents).unwrap();
                manifest["schema_documents"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({
                        "digest": schema_digest, "document": schema
                    }));
                manifest["bindings"].as_array_mut().unwrap().push(json!({
                    "id":"smoke", "kind":"activation_smoke", "entrypoint":"run",
                    "input_schema_digest":schema_digest, "output_schema_digest":schema_digest,
                    "permission":format!("{SLUG}.execute"), "idempotency":"none",
                    "limit_profile":"standard", "capabilities":[]
                }));
                let bytes = serde_json::to_vec(&manifest).unwrap();
                rustok_modules::ModuleArtifactSourceManifest::parse(&bytes)
                    .unwrap()
                    .to_json_bytes()
                    .unwrap()
            }
            "src/lib.rs" => {
                let source = String::from_utf8(file.contents.clone()).unwrap();
                let marker = "    fn run(input: String) -> Result<String, String> {";
                assert_eq!(source.matches(marker).count(), 1);
                let dispatch = json!({
                    "dispatch_version":rustok_modules::ARTIFACT_BINDING_DISPATCH_ENVELOPE_VERSION,
                    "binding_id":"smoke", "binding_kind":"activation_smoke",
                    "phase":"lifecycle", "payload":{}
                });
                let output = json!({"version":version});
                source.replace(marker, &format!(
                    "{marker}\n        if input\n            == r#\"{dispatch}\"#\n        {{\n            return Ok(String::from(r#\"{output}\"#));\n        }}"
                )).into_bytes()
            }
            _ => file.contents.clone(),
        };
        fs::write(path, contents).unwrap();
    }
}

async fn verify_published_wasm(
    root: &Path,
    db: &DatabaseConnection,
    registry_id: &str,
    publications: &[(OciArtifactReference, OciArtifactReference)],
) {
    use rustok_sandbox::{
        CapabilityBrokerRouter, CapabilityName, ExecutorRegistry, FixtureCapabilityBroker,
        SandboxRuntime, wasm::WasmComponentExecutor,
    };
    use std::sync::Arc;

    let mut executors = ExecutorRegistry::new();
    executors
        .register_in_process(WasmComponentExecutor::new())
        .unwrap();
    // The original command declares an Events route, but the mounted smoke
    // call gets no grant. This local adapter has no platform side effects.
    let broker = CapabilityBrokerRouter::new()
        .route(
            CapabilityName::new("platform.events").unwrap(),
            Arc::new(FixtureCapabilityBroker::default()),
        )
        .unwrap();
    assert_eq!(publications.len(), VERSIONS.len());
    let releases = VERSIONS
        .into_iter()
        .zip(publications.iter().map(|(artifact, _)| artifact))
        .collect::<Vec<_>>();
    published_lifecycle::verify(
        root,
        db,
        SLUG,
        registry_id,
        &releases,
        published_lifecycle::FixtureRuntime {
            pool_id: "fixture-wasmtime-in-process",
            runtime_abi: MODULE_BUILD_RUNTIME_ABI,
            sandbox: SandboxRuntime::new(executors, Arc::new(broker)),
            capability_routes: vec!["platform.events".into()],
        },
    )
    .await;
}

#[tokio::test]
#[ignore = "called by local test launcher on the exact compiled component"]
async fn execute_platform_scenario() {
    let source = env_path("RUSTOK_MODULE_BUILD_SOURCE_DIR");
    let output = env_path("RUSTOK_MODULE_BUILD_OUTPUT_DIR");
    let scenario = LocalSandboxScenario::parse(&fs::read(source.join(SCENARIO)).unwrap()).unwrap();
    let bytes = fs::read(output.join("component.wasm")).unwrap();
    let component_digest = digest(&bytes);
    let manifest = rustok_modules::ModuleArtifactSourceManifest::parse(
        &fs::read(source.join(MODULE_ARTIFACT_SOURCE_MANIFEST_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest.slug(), SLUG);
    assert!(VERSIONS.contains(&manifest.version()));
    let harness = LocalSandboxHarness::wasm_component().unwrap();
    scenario.configure(&harness.fixtures()).unwrap();
    let context = SandboxContext::new(ExecutionPhase::Test);
    let result = harness
        .execute(SandboxRequest {
            subject: SandboxSubject::ModuleArtifact {
                installation_id: context.execution_id,
                slug: SLUG.into(),
                version: manifest.version().into(),
                digest: component_digest.clone(),
            },
            context,
            payload: SandboxPayload {
                executor: SandboxExecutorKind::WasmComponent,
                media_type: MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE.into(),
                digest: component_digest,
                runtime_abi: MODULE_BUILD_RUNTIME_ABI.into(),
                entrypoint: "run".into(),
                bytes,
            },
            input: scenario.input.clone(),
            rhai_scope: None,
            policy: scenario.policy.clone(),
        })
        .await;
    let outcome = scenario.evaluate(result).unwrap();
    let LocalSandboxScenarioOutcome::Success(actual) = &outcome else {
        panic!("template scenario must execute successfully");
    };
    assert_eq!(actual.metrics.capability_calls, 1);
    let comparison = scenario.comparison(&outcome).unwrap();
    fs::write(
        output.join("fixture-scenario-comparison.json"),
        serde_json::to_vec(&comparison).unwrap(),
    )
    .unwrap();
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().expect("fixture process status").is_none() {
            self.0.kill().expect("stop fixture process");
        }
        self.0.wait().expect("reap fixture process");
    }
}

fn spawn_worker(root: &Path, binary: &str, label: &str, signing: Option<(&str, &str)>) -> Process {
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join(format!("{label}.log")))
        .unwrap();
    let mut command = Command::new(env_path(binary));
    if let Some((name, mount)) = signing {
        command.env(name, root.join(mount));
    }
    if label == "worker-denied" {
        command
            .env(
                "RUSTOK_REGISTRY_VALIDATION_VERIFICATION_ENDPOINT",
                std::env::var("RUSTOK_PLATFORM_DENIED_VERIFY_ENDPOINT").unwrap(),
            )
            .env("RUSTOK_REGISTRY_VALIDATION_TRUST_POLICY_REVISION", "2");
    }
    Process(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
    )
}

async fn connect_build(worker: &mut Process) -> GrpcModuleBuildWorker {
    let tls = MutualTlsClientConfig::from_env_prefix("RUSTOK_PLATFORM_BUILD_CLIENT").unwrap();
    let endpoint = Endpoint::from_shared(std::env::var("RUSTOK_PLATFORM_BUILD_ENDPOINT").unwrap())
        .unwrap()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(300));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(
            worker.0.try_wait().unwrap().is_none(),
            "build worker exited before readiness"
        );
        if let Ok(client) =
            GrpcModuleBuildWorker::connect_with_tls(endpoint.clone(), tls.tls_config()).await
            && client.check_readiness().await.is_ok()
        {
            return client;
        }
        assert!(Instant::now() < deadline, "build worker readiness deadline");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// Discard one *actual* worker reply to exercise the owner's recovery-only path.
// The real worker still records its exact terminal receipt and signs once.
struct ObservedBuildWorker {
    client: GrpcModuleBuildWorker,
    lose_reply: bool,
}
#[async_trait::async_trait]
impl ModuleBuildWorker for ObservedBuildWorker {
    async fn execute_build(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        let result = self
            .client
            .execute_build(request, fence)
            .await
            .expect("actual build-worker result");
        if self.lose_reply {
            assert_eq!(result.outcome, ModuleBuildOutcome::Succeeded, "{result:?}");
            return Err(ModuleBuildProtocolError::Transport(
                "fixture lost the completed reply".into(),
            ));
        }
        Ok(result)
    }

    async fn recover_completed(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        self.client.recover_completed(request, fence).await
    }
}

async fn snapshot(
    owner: &SeaOrmModuleGovernanceService,
    request_id: &str,
    actor: Uuid,
) -> ModuleGovernancePublishRequestStatusSnapshot {
    owner
        .publish_request_status_snapshot(
            request_id,
            Some(&ModuleGovernanceActorContext {
                principal: principal(actor),
                can_manage_modules: true,
            }),
        )
        .await
        .unwrap()
        .unwrap()
}

async fn wait_status(
    owner: &SeaOrmModuleGovernanceService,
    request_id: &str,
    reviewer: Uuid,
    worker: &mut Process,
    expected: &str,
) -> ModuleGovernancePublishRequestStatusSnapshot {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        assert!(
            worker.0.try_wait().unwrap().is_none(),
            "validation worker exited"
        );
        let state = snapshot(owner, request_id, reviewer).await;
        if matches!(state.request.status.as_str(), "approved" | "rejected") {
            assert_eq!(
                state.request.status, expected,
                "owner errors: {:?}",
                state.request.errors
            );
            return state;
        }
        assert!(Instant::now() < deadline, "{:?}", state.request);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn count(db: &DatabaseConnection, sql: &str, values: Vec<sea_orm::Value>) -> i64 {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        sql,
        values,
    ))
    .await
    .unwrap()
    .unwrap()
    .try_get("", "count")
    .unwrap()
}

fn author_signature(root: &Path, bundle: &[u8]) -> String {
    let key = root.join("platform-author.key");
    let public = root.join("platform-author.pub");
    let data = root.join("platform-bundle.json");
    let sig = root.join("platform-author.sig");
    fs::write(&data, bundle).unwrap();
    if !key.exists() {
        assert!(
            Command::new("openssl")
                .args([
                    "genpkey",
                    "-algorithm",
                    "ED25519",
                    "-out",
                    key.to_str().unwrap()
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
    }
    for args in [
        vec![
            "pkey",
            "-in",
            key.to_str().unwrap(),
            "-pubout",
            "-out",
            public.to_str().unwrap(),
        ],
        vec![
            "pkeyutl",
            "-sign",
            "-inkey",
            key.to_str().unwrap(),
            "-rawin",
            "-in",
            data.to_str().unwrap(),
            "-out",
            sig.to_str().unwrap(),
        ],
        vec![
            "pkeyutl",
            "-verify",
            "-pubin",
            "-inkey",
            public.to_str().unwrap(),
            "-rawin",
            "-in",
            data.to_str().unwrap(),
            "-sigfile",
            sig.to_str().unwrap(),
        ],
    ] {
        assert!(
            Command::new("openssl")
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
    }
    hex::encode(Sha256::digest(fs::read(sig).unwrap()))
}

fn publish_command(
    request_id: &str,
    revision: i64,
    author: Uuid,
    reviewer: Uuid,
) -> ModulePublishRequestPublicationCommand {
    ModulePublishRequestPublicationCommand {
        request_id: request_id.into(),
        expected_revision: revision,
        context: context(reviewer, None),
        actor_principal: principal(reviewer),
        actor_can_manage_modules: true,
        expected_publisher_id: author.to_string(),
        reason: None,
        reason_code: None,
    }
}

fn write_publications(
    root: &Path,
    publications: Vec<(OciArtifactReference, OciArtifactReference)>,
) {
    assert_ne!(publications[0].0.digest, publications[1].0.digest);
    let references = publications
        .into_iter()
        .flat_map(|(artifact, signature)| [artifact, signature])
        .collect::<Vec<_>>();
    fs::write(
        root.join("owner-published.json"),
        serde_json::to_vec(&references).unwrap(),
    )
    .unwrap();
    fs::remove_file(root.join("platform-author.key")).unwrap();
}

#[tokio::test]
#[ignore = "requires migrated disposable PostgreSQL, real mTLS build and verifier workers, local test launcher, HTTPS OCI and Vault Transit"]
async fn platform_built_owner_publication_recovers_worker_reply_and_requires_separate_authority() {
    let root = env_path("RUSTOK_KMS_PUBLICATION_FIXTURE");
    let db_url = std::env::var("RUSTOK_REGISTRY_VALIDATION_DATABASE_URL").unwrap();
    let db = Database::connect(db_url.clone()).await.unwrap();
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    let owner = ModuleControlPlane::new(db.clone()).publication();
    assert!(
        owner
            .published_artifact_contracts()
            .await
            .unwrap()
            .is_empty()
    );
    let layout = rustok_runtime::resolve_instance_layout_from_environment().unwrap();
    rustok_runtime::prepare_instance_layout(&layout).unwrap();
    fs::copy(root.join("broker"), layout.root().join("broker")).unwrap();
    let fixture: Value =
        serde_json::from_slice(&fs::read(root.join("publication.json")).unwrap()).unwrap();
    fs::copy(
        fixture["cosign"].as_str().unwrap(),
        layout.root().join("cosign"),
    )
    .unwrap();
    let mut storage_config = StorageConfig::default();
    storage_config.bind_local_base_dir(layout.storage());
    let storage = StorageRuntime::from_config(&storage_config).await.unwrap();

    let author = Uuid::new_v4();
    let reviewer = Uuid::new_v4();
    let tenant = Uuid::new_v4();
    let project = "fixture:platform-built";
    let mut publications = Vec::new();
    for (index, version) in VERSIONS.into_iter().enumerate() {
        let source = root.join(format!("platform-source-{version}"));
        let previous_catalog = owner.published_artifact_contracts().await.unwrap();
        assert_eq!(previous_catalog.len(), index);
        let archive = ModuleAuthoringSourceArchiveBuilder::new()
            .unwrap()
            .prepare(
                &source,
                &root.join(format!("platform-source-{version}.tar")),
            )
            .unwrap();
        let scenario =
            LocalSandboxScenario::parse(&fs::read(source.join(SCENARIO)).unwrap()).unwrap();
        let authoring =
            SeaOrmModuleAuthoringBuildService::new(db.clone(), root.join("source-cas")).unwrap();
        let command = ModuleAuthoringBuildCommand {
            context: context(author, Some(tenant)),
            project_id: project.into(),
            source_digest: archive.source_digest().into(),
            scenario: ModuleBuildScenario {
                source_path: SCENARIO.into(),
                digest: scenario.canonical_digest().unwrap(),
            },
            expected_module_slug: SLUG.into(),
            expected_version: version.into(),
            parent_release: None,
            rust_toolchain: rustok_module_template::RUST_TOOLCHAIN.into(),
            sdk_version: rustok_module_sdk::SDK_VERSION.into(),
            template_version: rustok_module_template::TEMPLATE_VERSION.into(),
            dependency_lock_digest: digest(&fs::read(source.join("Cargo.lock")).unwrap()),
        };
        let builds = SeaOrmModuleBuildService::new(db.clone());
        let denied = authoring
            .submit_build(command.clone(), archive.clone())
            .await
            .unwrap();
        assert!(denied.build_created);
        assert!(denied.source_created);
        let replay = authoring
            .submit_build(command.clone(), archive.clone())
            .await
            .unwrap();
        assert_eq!(replay.request_id, denied.request_id);
        assert!(!replay.build_created);
        assert!(!replay.source_created);
        assert_eq!(replay.source_reference, denied.source_reference);
        let mut denied_worker = spawn_worker(
            &root,
            "RUSTOK_PLATFORM_BUILD_WORKER",
            "build-denied",
            Some((
                "RUSTOK_MODULE_BUILD_COSIGN_SIGNING_ENV_FILE",
                "denied-env.json",
            )),
        );
        let client = ObservedBuildWorker {
            client: connect_build(&mut denied_worker).await,
            lose_reply: false,
        };
        builds
            .dispatch_queued(tenant, denied.request_id, project, 1, &client)
            .await
            .unwrap();
        let rejected = builds
            .load_completed(tenant, denied.request_id)
            .await
            .unwrap();
        assert_eq!(
            rejected.result.outcome,
            ModuleBuildOutcome::Failed(rustok_modules::ModuleBuildFailureCode::PublicationFailed),
            "{rejected:?}"
        );
        assert!(rejected.result.publication.is_none());
        assert_eq!(
            owner.published_artifact_contracts().await.unwrap(),
            previous_catalog
        );
        drop(denied_worker);

        // A failed terminal build is never restarted. Author submits a fresh owner
        // request for the same exact reviewed source with a fresh idempotency key.
        let mut retry_command = command;
        retry_command.context = context(author, Some(tenant));
        let built = authoring
            .submit_build(retry_command, archive)
            .await
            .unwrap();
        assert_ne!(built.request_id, denied.request_id);
        let mut build_worker = spawn_worker(
            &root,
            "RUSTOK_PLATFORM_BUILD_WORKER",
            "build-authorized",
            Some((
                "RUSTOK_MODULE_BUILD_COSIGN_SIGNING_ENV_FILE",
                "signer-env.json",
            )),
        );
        let lost = ObservedBuildWorker {
            client: connect_build(&mut build_worker).await,
            lose_reply: true,
        };
        assert!(matches!(
            builds
                .dispatch_queued(tenant, built.request_id, project, 1, &lost)
                .await,
            Err(ModuleBuildProtocolError::ReconciliationRequired)
        ));
        assert!(
            builds
                .load_completed(tenant, built.request_id)
                .await
                .is_err()
        );
        let recovered = builds
            .dispatch_queued(tenant, built.request_id, project, 1, &lost)
            .await
            .unwrap();
        assert!(recovered.created);
        let completed = builds
            .load_completed(tenant, built.request_id)
            .await
            .unwrap();
        assert_eq!(completed.result.outcome, ModuleBuildOutcome::Succeeded);
        assert_eq!(completed.request.source.digest, built.source_digest);
        assert!(completed.result.publication.is_some());
        let publication = completed.result.publication.as_ref().unwrap();
        assert!(matches!(
            builds
                .dispatch_queued(tenant, built.request_id, project, 1, &lost)
                .await,
            Err(ModuleBuildProtocolError::NotQueued)
        ));
        drop(build_worker);
        // The default Core profile is the durable Outbox; both original queue
        // and terminal events are exactly-once owner facts under this profile.
        for event_type in ["module.build.queued", "module.build.completed"] {
            assert_eq!(count(&db, "SELECT count(*) AS count FROM sys_events WHERE CAST(tenant_id AS TEXT)=$1 AND event_type=$2", vec![tenant.to_string().into(),event_type.into()]).await, i64::try_from((index + 1) * 2).unwrap());
        }

        let publish_intent = ModuleAuthoringPublishCommand {
            context: context(author, Some(tenant)),
            build_request_id: built.request_id,
            slug: SLUG.into(),
            version: version.into(),
            crate_name: SLUG.replace('_', "-"),
            default_locale: "en".into(),
            name: "Owner Platform Fixture".into(),
            description: "A disposable platform-built Rust module for real publication evidence."
                .into(),
            license: "MIT".into(),
            marketplace_category: Some("utilities".into()),
            marketplace_tags: vec![],
        };
        let bundle = build_module_publish_bundle(
            &publish_intent.validation_contract().unwrap(),
            ModulePublishBundleFiles {
                source_manifest: fs::read_to_string(
                    source.join(MODULE_ARTIFACT_SOURCE_MANIFEST_FILE),
                )
                .unwrap(),
                crate_manifest: fs::read_to_string(source.join("Cargo.toml")).unwrap(),
                admin_manifest: None,
                storefront_manifest: None,
            },
        )
        .unwrap();
        // A new slug requires the explicit host management authority. Only the
        // first request creation uses it; staging and author evidence are author-scoped.
        let create = ModulePublishRequestCreateCommand {
            slug: SLUG.into(),
            version: version.into(),
            crate_name: publish_intent.crate_name.clone(),
            default_locale: publish_intent.default_locale.clone(),
            ownership: "third_party".into(),
            trust_level: "sandboxed".into(),
            license: publish_intent.license.clone(),
            entry_type: None,
            artifact_origin: ModulePublicationArtifactOrigin::PlatformBuilt,
            marketplace: json!({"category":"utilities","tags":[]}),
            ui_packages: json!({"admin":null,"storefront":null}),
            name: publish_intent.name.clone(),
            description: publish_intent.description.clone(),
            context: context(author, None),
            actor_principal: principal(author),
            actor_can_manage_modules: index == 0,
        };
        let mut unauthorized = create.clone();
        unauthorized.actor_can_manage_modules = false;
        unauthorized.context = context(Uuid::new_v4(), None);
        unauthorized.actor_principal = principal(unauthorized.context.actor_id);
        assert!(owner.create_publish_request(unauthorized).await.is_err());
        let request_id = owner.create_publish_request(create.clone()).await.unwrap();
        assert_eq!(
            owner.create_publish_request(create).await.unwrap(),
            request_id
        );
        let draft = snapshot(&owner, &request_id, author).await;
        let attach = ModulePublishArtifactAttachCommand {
            request_id: request_id.clone(),
            expected_revision: draft.request.revision,
            context: context(author, None),
            actor_principal: principal(author),
            actor_can_manage_modules: false,
            checksum_sha256: hex::encode(Sha256::digest(&bundle)),
            artifact_size: bundle.len() as i64,
            content_type: MODULE_PUBLISH_BUNDLE_CONTENT_TYPE.into(),
        };
        let attached = owner
            .upload_publish_artifact_bytes(attach.clone(), &storage, bundle.clone().into())
            .await
            .unwrap();
        assert_eq!(
            owner
                .upload_publish_artifact_bytes(attach, &storage, bundle.clone().into())
                .await
                .unwrap(),
            attached
        );
        let submitted = snapshot(&owner, &request_id, author).await;
        let stage = ModulePublishPlatformBuildStageCommand {
            request_id: request_id.clone(),
            expected_revision: submitted.request.revision,
            context: context(author, Some(tenant)),
            build_request_id: built.request_id,
            actor_principal: principal(author),
            actor_can_manage_modules: false,
        };
        let mut wrong = stage.clone();
        wrong.build_request_id = denied.request_id;
        assert!(owner.stage_platform_build(wrong).await.is_err());
        let staged = owner.stage_platform_build(stage.clone()).await.unwrap();
        let replay = owner.stage_platform_build(stage).await.unwrap();
        assert_eq!(staged.staging_id, replay.staging_id);
        assert!(!replay.created);
        let signed = owner
            .record_author_signature_evidence(ModuleAuthorSignatureEvidenceCommand {
                request_id: request_id.clone(),
                expected_revision: staged.request_revision,
                context: context(author, None),
                actor_can_manage_modules: false,
                evidence_reference: "fixture://platform/author-signature".into(),
                signature_digest_sha256: author_signature(&root, &bundle),
                signer_identity: format!("fixture-author:{author}"),
                policy_revision: "fixture-ed25519".into(),
                actor_principal: principal(author),
            })
            .await
            .unwrap();
        let enqueue = ModuleValidationJobEnqueueCommand {
            request_id: request_id.clone(),
            expected_revision: signed.request_revision,
            context: context(author, None),
            actor_principal: principal(author),
            actor_can_manage_modules: false,
            allow_rejected_retry: false,
        };
        let queued = owner.enqueue_validation_job(enqueue.clone()).await.unwrap();
        assert!(queued.queued);
        assert_eq!(owner.enqueue_validation_job(enqueue).await.unwrap(), queued);
        let pending = snapshot(&owner, &request_id, author).await;
        assert!(
            owner
                .publish_request(publish_command(
                    &request_id,
                    pending.request.revision,
                    author,
                    reviewer
                ))
                .await
                .is_err()
        );

        // An independent verifier with the wrong reviewed builder policy must
        // reject even the correctly KMS-signed artifact. The owner must not
        // turn the worker's build-service receipt into an implicit admission.
        let mut denied_validation = spawn_worker(
            &root,
            "RUSTOK_OWNER_PUBLICATION_WORKER",
            "worker-denied",
            Some((
                "RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_ENV_FILE",
                "signer-env.json",
            )),
        );
        let refused = wait_status(
            &owner,
            &request_id,
            reviewer,
            &mut denied_validation,
            "rejected",
        )
        .await;
        drop(denied_validation);
        assert!(
            owner
                .publish_request(publish_command(
                    &request_id,
                    refused.request.revision,
                    author,
                    reviewer
                ))
                .await
                .is_err()
        );
        assert_eq!(
            owner.published_artifact_contracts().await.unwrap(),
            previous_catalog
        );
        for kind in [
            "build_service_attestation",
            "platform_admission",
            "marketplace_approval",
        ] {
            assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_publication_evidence WHERE request_id=$1 AND authority=$2", vec![request_id.clone().into(),kind.into()]).await, 0);
        }
        let retry = owner
            .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
                request_id: request_id.clone(),
                expected_revision: refused.request.revision,
                context: context(author, None),
                actor_principal: principal(author),
                actor_can_manage_modules: false,
                allow_rejected_retry: true,
            })
            .await
            .unwrap();
        assert!(retry.queued);
        assert_ne!(queued.validation_job_id, retry.validation_job_id);
        let mut validation = spawn_worker(
            &root,
            "RUSTOK_OWNER_PUBLICATION_WORKER",
            "worker-authorized",
            Some((
                "RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_ENV_FILE",
                "signer-env.json",
            )),
        );
        let approved =
            wait_status(&owner, &request_id, reviewer, &mut validation, "approved").await;
        assert!(!approved.approval_override_required);
        assert_eq!(
            owner.published_artifact_contracts().await.unwrap(),
            previous_catalog
        );
        assert!(
            owner
                .publish_request(publish_command(
                    &request_id,
                    approved.request.revision,
                    author,
                    author
                ))
                .await
                .is_err()
        );
        let publish = publish_command(&request_id, approved.request.revision, author, reviewer);
        let decision = owner.publish_request(publish.clone()).await.unwrap();
        assert_eq!(decision.resulting_status, "published");
        assert_eq!(owner.publish_request(publish).await.unwrap(), decision);
        drop(validation);

        for kind in [
            "author_signature",
            "build_service_attestation",
            "platform_admission",
            "marketplace_approval",
        ] {
            assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_publication_evidence WHERE request_id=$1 AND authority=$2", vec![request_id.clone().into(),kind.into()]).await, 1);
        }
        assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_governance_events WHERE request_id=$1 AND event_type='release_published'", vec![request_id.clone().into()]).await, 1);
        let reopened =
            ModuleControlPlane::new(Database::connect(db_url.clone()).await.unwrap()).publication();
        let contracts = reopened.published_artifact_contracts().await.unwrap();
        assert_eq!(contracts.len(), index + 1);
        assert!(
            previous_catalog
                .iter()
                .all(|prior| contracts.contains(prior))
        );
        let contract = contracts
            .iter()
            .find(|contract| contract.descriptor.version == version)
            .unwrap();
        assert_eq!(contract.descriptor.slug, SLUG);
        assert_eq!(contract.descriptor.version, version);
        assert_eq!(
            contract.artifact.origin,
            ModuleMarketplaceArtifactOrigin::PlatformBuilt
        );
        assert_eq!(
            contract.artifact.runtime_kind,
            ModuleMarketplaceRuntimeKind::WasmComponent
        );
        assert_eq!(
            contract.artifact.source_digest,
            completed.request.source.digest
        );
        assert_eq!(
            contract.artifact.payload_digest,
            completed.result.component_digest.as_ref().unwrap().as_str()
        );
        assert_eq!(
            contract.artifact.oci_manifest_digest,
            publication.artifact.digest
        );
        assert_eq!(
            contract.artifact.repository,
            publication.artifact.repository
        );
        assert_eq!(contract.artifact.evidence.len(), 6);
        for kind in [
            ModuleMarketplaceEvidenceKind::AuthorSignature,
            ModuleMarketplaceEvidenceKind::BuildServiceAttestation,
            ModuleMarketplaceEvidenceKind::Sbom,
            ModuleMarketplaceEvidenceKind::Provenance,
            ModuleMarketplaceEvidenceKind::PlatformAdmission,
            ModuleMarketplaceEvidenceKind::MarketplaceApproval,
        ] {
            assert_eq!(
                contract
                    .artifact
                    .evidence
                    .iter()
                    .filter(|value| value.kind == kind)
                    .count(),
                1
            );
        }
        publications.push((
            publication.artifact.clone(),
            publication.signature_manifest.clone(),
        ));
    }
    // The optional server ingress mode consumes this actual catalog on the
    // untouched database and initializes the real compiled Core composition.
    // The standalone owner fixture uses its own synthetic native snapshot.
    if std::env::var_os("RUSTOK_OWNER_SERVER_INGRESS").is_none() {
        verify_published_wasm(&root, &db, "fixture-registry", &publications).await;
    }
    write_publications(&root, publications);
}

#[tokio::test]
#[ignore = "requires independently compiled external WASM, migrated PostgreSQL, HTTPS OCI, Vault Transit and independent mTLS verifiers"]
async fn external_prebuilt_owner_publication_requires_verified_exact_oci_identity() {
    use rustok_build_publication::{
        CommandRegistryCredentialBroker, CosignArtifactSigner, CosignSigningEnvironment,
        CosignSigningMode, publish_signed_oci_artifact,
    };
    use rustok_modules::{
        ArtifactAdmissionLimits, ArtifactVerificationEvidence, ControlPlaneInfrastructure,
        ModuleArtifactSourceManifest, ModuleExternalArtifactIdentity,
        ModuleExternalPrebuiltStageCommand, ModuleExternalSourceEvidence,
        ModulePlatformAdmissionCommand, ModulePublishValidationContract, OciArtifactEvidence,
        OciArtifactPublicationBundle, OciArtifactPublicationTarget, TrustEvidenceKind,
        TrustVerificationRequest, TrustVerifier, build_external_module_publish_bundle,
        canonical_artifact_descriptor_digest,
    };
    use rustok_verification_transport::GrpcTrustVerifier;
    use sea_orm::TransactionTrait;

    let root = env_path("RUSTOK_KMS_PUBLICATION_FIXTURE");
    let db_url = std::env::var("RUSTOK_REGISTRY_VALIDATION_DATABASE_URL").unwrap();
    let db = Database::connect(db_url.clone()).await.unwrap();
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    let owner = ModuleControlPlane::new(db.clone()).publication();
    assert!(
        owner
            .published_artifact_contracts()
            .await
            .unwrap()
            .is_empty()
    );
    let fixture: Value =
        serde_json::from_slice(&fs::read(root.join("publication.json")).unwrap()).unwrap();
    let string = |key: &str| fixture[key].as_str().unwrap().to_owned();
    let target: OciArtifactPublicationTarget =
        serde_json::from_value(fixture["target"].clone()).unwrap();
    let layout = rustok_runtime::resolve_instance_layout_from_environment().unwrap();
    rustok_runtime::prepare_instance_layout(&layout).unwrap();
    fs::copy(root.join("broker"), layout.root().join("broker")).unwrap();
    fs::copy(string("cosign"), layout.root().join("cosign")).unwrap();
    let mut storage_config = StorageConfig::default();
    storage_config.bind_local_base_dir(layout.storage());
    let storage = StorageRuntime::from_config(&storage_config).await.unwrap();

    let author = Uuid::new_v4();
    let operator = Uuid::new_v4();
    let reviewer = Uuid::new_v4();
    let mut publications = Vec::new();
    for (index, version) in VERSIONS.into_iter().enumerate() {
        let source = root.join(format!("platform-source-{version}"));
        let output = root.join(format!("external-output-{version}"));
        let previous_catalog = owner.published_artifact_contracts().await.unwrap();
        assert_eq!(previous_catalog.len(), index);
        // The independent author has already compiled and run the exact component.
        // The publication worker never launches or signs this build.
        let archive = ModuleAuthoringSourceArchiveBuilder::new()
            .unwrap()
            .prepare(
                &source,
                &root.join(format!("external-source-{version}.tar")),
            )
            .unwrap();
        let source_digest = archive.source_digest().to_owned();
        let source_manifest = fs::read(source.join(MODULE_ARTIFACT_SOURCE_MANIFEST_FILE)).unwrap();
        let payload = fs::read(output.join("component.wasm")).unwrap();
        let payload_digest = digest(&payload);
        let build: Value =
            serde_json::from_slice(&fs::read(output.join("external-build-evidence.json")).unwrap())
                .unwrap();
        assert_eq!(build["component_digest"], payload_digest);
        assert_eq!(
            build["lock_digest"],
            digest(&fs::read(source.join("Cargo.lock")).unwrap())
        );
        let descriptor = ModuleArtifactSourceManifest::parse(&source_manifest)
            .unwrap()
            .finalize(payload_digest.clone())
            .unwrap();
        let evidence = |bytes: Vec<u8>| OciArtifactEvidence {
            digest: digest(&bytes),
            bytes,
        };
        let provenance = evidence(serde_json::to_vec(&json!({
            "_type":"https://in-toto.io/Statement/v1",
            "predicateType":"https://slsa.dev/provenance/v1",
            "subject":[{"name":"component.wasm","digest":{"sha256":payload_digest.trim_start_matches("sha256:")}}],
            "predicate":{"buildDefinition":{"buildType":"https://fixture.rustok.invalid/external-wasm",
                "externalParameters":{"source":{"uri":"https://fixture.rustok.invalid/external-source","ref":"externally-built","digest":source_digest}},
                "resolvedDependencies":[{"uri":"https://fixture.rustok.invalid/external-source","digest":{"sha256":source_digest.trim_start_matches("sha256:")}}]},
                "runDetails":{"builder":{"id":"https://fixture.rustok.invalid/external-author"}}}
        })).unwrap());
        let broker = CommandRegistryCredentialBroker::new(
            PathBuf::from(string("broker")),
            string("broker_digest"),
        )
        .unwrap();
        let signer = CosignArtifactSigner::new(
            PathBuf::from(string("cosign")),
            string("cosign_digest"),
            string("key_reference"),
            target.clone(),
            CosignSigningMode::PrivateKeyOnly,
            CosignSigningEnvironment::from_mount(Some(&root.join("signer-env.json"))).unwrap(),
        )
        .unwrap();
        let publication = publish_signed_oci_artifact(
            &broker,
            &signer,
            &target,
            OciArtifactPublicationBundle {
                descriptor: descriptor.clone(),
                payload_media_type: MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE.into(),
                payload,
                sbom: evidence(fs::read(output.join("sbom.cdx.json")).unwrap()),
                provenance,
            },
            ArtifactAdmissionLimits::default(),
            Duration::from_secs(90),
            Duration::from_secs(10),
        )
        .await
        .unwrap();

        let tls = MutualTlsClientConfig::from_env_prefix("RUSTOK_REGISTRY_VALIDATION_VERIFICATION")
            .unwrap();
        let verifier = GrpcTrustVerifier::connect_with_tls(
            Endpoint::from_shared(
                std::env::var("RUSTOK_REGISTRY_VALIDATION_VERIFICATION_ENDPOINT").unwrap(),
            )
            .unwrap(),
            tls.tls_config(),
        )
        .await
        .unwrap();
        verifier.check_readiness().await.unwrap();
        let trust_request = TrustVerificationRequest {
            reference: publication.artifact.clone(),
            descriptor: descriptor.clone(),
            trust_policy_revision: 3,
            capability_policy_revision: 5,
            expected_alloy_workspace_provenance: None,
        };
        let verified = verifier.verify(trust_request.clone()).await.unwrap();
        assert!(verified.admitted_for(&trust_request));
        let provenance = verified
            .evidence
            .iter()
            .find(|e| e.kind == TrustEvidenceKind::Provenance)
            .unwrap()
            .clone();
        let identity = ModuleExternalArtifactIdentity {
            reference: publication.artifact.clone(),
            payload_digest: payload_digest.clone(),
            descriptor_digest: canonical_artifact_descriptor_digest(&descriptor),
        };
        let validation_contract = ModulePublishValidationContract {
            slug: SLUG.into(),
            version: version.into(),
            crate_name: SLUG.replace('_', "-"),
            module_name: "Owner Platform Fixture".into(),
            module_description: "An independently compiled external fixture.".into(),
            ownership: "third_party".into(),
            trust_level: "sandboxed".into(),
            license: "MIT".into(),
            entry_type: None,
            marketplace_category: Some("utilities".into()),
            marketplace_tags: vec![],
            admin_ui_crate_name: None,
            storefront_ui_crate_name: None,
            admin_support_crate_name: None,
            storefront_support_crate_name: None,
        };
        let files = ModulePublishBundleFiles {
            source_manifest: String::from_utf8(source_manifest).unwrap(),
            crate_manifest: fs::read_to_string(source.join("Cargo.toml")).unwrap(),
            admin_manifest: None,
            storefront_manifest: None,
        };
        let bundle =
            build_external_module_publish_bundle(&validation_contract, files, identity.clone())
                .unwrap();
        let attachment_digest = digest(&bundle);
        assert_ne!(attachment_digest, payload_digest);
        assert_ne!(attachment_digest, identity.reference.digest);

        let create = ModulePublishRequestCreateCommand {
            slug: SLUG.into(),
            version: version.into(),
            crate_name: validation_contract.crate_name.clone(),
            default_locale: "en".into(),
            ownership: validation_contract.ownership.clone(),
            trust_level: validation_contract.trust_level.clone(),
            license: validation_contract.license.clone(),
            entry_type: None,
            artifact_origin: ModulePublicationArtifactOrigin::ExternalPrebuilt,
            marketplace: json!({"category":"utilities","tags":[]}),
            ui_packages: json!({"admin":null,"storefront":null}),
            name: validation_contract.module_name,
            description: validation_contract.module_description,
            context: context(author, None),
            actor_principal: principal(author),
            actor_can_manage_modules: index == 0,
        };
        let mut unauthorized = create.clone();
        unauthorized.actor_can_manage_modules = false;
        unauthorized.context = context(Uuid::new_v4(), None);
        unauthorized.actor_principal = principal(unauthorized.context.actor_id);
        assert!(owner.create_publish_request(unauthorized).await.is_err());
        let request_id = owner.create_publish_request(create.clone()).await.unwrap();
        assert_eq!(
            owner.create_publish_request(create).await.unwrap(),
            request_id
        );
        let draft = snapshot(&owner, &request_id, author).await;
        owner
            .upload_publish_artifact_bytes(
                ModulePublishArtifactAttachCommand {
                    request_id: request_id.clone(),
                    expected_revision: draft.request.revision,
                    context: context(author, None),
                    actor_principal: principal(author),
                    actor_can_manage_modules: false,
                    checksum_sha256: hex::encode(Sha256::digest(&bundle)),
                    artifact_size: bundle.len() as i64,
                    content_type: MODULE_PUBLISH_BUNDLE_CONTENT_TYPE.into(),
                },
                &storage,
                bundle.clone().into(),
            )
            .await
            .unwrap();
        let submitted = snapshot(&owner, &request_id, author).await;
        assert_eq!(
            submitted.next_action,
            Some(rustok_modules::ModuleGovernancePublishRequestNextAction::StageExternalPrebuilt)
        );
        assert!(
            owner
                .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
                    request_id: request_id.clone(),
                    expected_revision: submitted.request.revision,
                    context: context(author, None),
                    actor_principal: principal(author),
                    actor_can_manage_modules: false,
                    allow_rejected_retry: false,
                })
                .await
                .is_err()
        );

        let stage = ModuleExternalPrebuiltStageCommand {
            request_id: request_id.clone(),
            expected_revision: submitted.request.revision,
            context: context(operator, None),
            artifact_digest: attachment_digest,
            external_artifact: identity.clone(),
            source_evidence: ModuleExternalSourceEvidence::Reproducible {
                reference: "https://fixture.rustok.invalid/external-source".into(),
                digest: source_digest.clone(),
            },
            provenance_reference: provenance.reference,
            provenance_digest: provenance.digest,
            provenance_policy_revision: "trust:3;capability:5".into(),
            quarantine_review_reference: "fixture://external/isolated-review".into(),
            quarantine_policy_revision: "fixture-quarantine".into(),
            quarantine_approved_by_principal: principal(operator),
            actor_principal: principal(operator),
            actor_can_manage_modules: true,
        };
        let mut invalid = stage.clone();
        invalid.actor_can_manage_modules = false;
        assert!(owner.stage_external_prebuilt(invalid).await.is_err());
        let mut invalid = stage.clone();
        invalid.artifact_digest = payload_digest.clone();
        assert!(owner.stage_external_prebuilt(invalid).await.is_err());
        let staged = owner.stage_external_prebuilt(stage.clone()).await.unwrap();
        let replay = owner.stage_external_prebuilt(stage.clone()).await.unwrap();
        assert_eq!(staged.staging_id, replay.staging_id);
        assert!(!replay.created);
        let mut changed = stage.clone();
        changed.external_artifact.descriptor_digest = digest(b"foreign descriptor");
        assert!(owner.stage_external_prebuilt(changed).await.is_err());
        let signed = owner
            .record_author_signature_evidence(ModuleAuthorSignatureEvidenceCommand {
                request_id: request_id.clone(),
                expected_revision: staged.request_revision,
                context: context(author, None),
                actor_can_manage_modules: false,
                evidence_reference: "fixture://external/author-signature".into(),
                signature_digest_sha256: author_signature(&root, &bundle),
                signer_identity: format!("fixture-author:{author}"),
                policy_revision: "fixture-ed25519".into(),
                actor_principal: principal(author),
            })
            .await
            .unwrap();
        let enqueue = ModuleValidationJobEnqueueCommand {
            request_id: request_id.clone(),
            expected_revision: signed.request_revision,
            context: context(author, None),
            actor_principal: principal(author),
            actor_can_manage_modules: false,
            allow_rejected_retry: false,
        };
        let queued = owner.enqueue_validation_job(enqueue.clone()).await.unwrap();
        assert_eq!(owner.enqueue_validation_job(enqueue).await.unwrap(), queued);
        let pending = snapshot(&owner, &request_id, author).await;
        // Real verifier evidence alone must not bypass the current validation-job fence.
        assert!(
            owner
                .record_platform_admission(ModulePlatformAdmissionCommand {
                    request_id: request_id.clone(),
                    validation_claim: None,
                    expected_revision: pending.request.revision,
                    stage_revision: staged.stage_revision,
                    registry_id: "fixture-external-registry".into(),
                    reference: identity.reference.clone(),
                    descriptor: descriptor.clone(),
                    evidence: ArtifactVerificationEvidence {
                        manifest_digest: identity.reference.digest.clone(),
                        payload_digest: payload_digest.clone(),
                        media_type: MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE.into(),
                        signer_identity: verified.signer_identity,
                        trust_policy_revision: verified.trust_policy_revision,
                        capability_policy_revision: verified.capability_policy_revision,
                        signature_verified: verified.signature_verified,
                        provenance_verified: verified.provenance_verified,
                        sbom_verified: verified.sbom_verified,
                        license_policy_verified: verified.license_policy_verified,
                        vulnerability_policy_verified: verified.vulnerability_policy_verified,
                        evidence: verified.evidence,
                        verified_at: ControlPlaneInfrastructure::default().now()
                    },
                    actor_principal: json!({"kind":"service","id":"fixture-validation-worker"})
                })
                .await
                .is_err()
        );

        assert!(
            owner
                .publish_request(publish_command(
                    &request_id,
                    pending.request.revision,
                    author,
                    reviewer
                ))
                .await
                .is_err()
        );

        let signing = Some((
            "RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_ENV_FILE",
            "denied-env.json",
        ));
        let mut denied = spawn_worker(
            &root,
            "RUSTOK_OWNER_PUBLICATION_WORKER",
            "worker-denied",
            signing,
        );
        let refused = wait_status(&owner, &request_id, reviewer, &mut denied, "rejected").await;
        drop(denied);
        assert!(
            owner
                .publish_request(publish_command(
                    &request_id,
                    refused.request.revision,
                    author,
                    reviewer
                ))
                .await
                .is_err()
        );
        assert_eq!(
            owner.published_artifact_contracts().await.unwrap(),
            previous_catalog
        );
        assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_publication_evidence WHERE request_id=$1 AND authority='platform_admission'", vec![request_id.clone().into()]).await, 0);
        let retry = owner
            .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
                request_id: request_id.clone(),
                expected_revision: refused.request.revision,
                context: context(author, None),
                actor_principal: principal(author),
                actor_can_manage_modules: false,
                allow_rejected_retry: true,
            })
            .await
            .unwrap();
        assert!(retry.queued);
        assert_ne!(retry.validation_job_id, queued.validation_job_id);
        // Fault injection on the disposable PostgreSQL fixture: admission commits
        // in its own transaction, but the job-result transaction cannot commit.
        // This deterministically places worker loss in the exact crash window.
        db.execute_unprepared("CREATE FUNCTION fixture_interrupt_validation_settlement() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.status='succeeded' THEN RAISE EXCEPTION 'fixture: interrupted validation settlement'; END IF; RETURN NEW; END $$;
            CREATE TRIGGER fixture_interrupt_validation_settlement BEFORE UPDATE ON registry_validation_jobs FOR EACH ROW EXECUTE FUNCTION fixture_interrupt_validation_settlement()").await.unwrap();
        let mut interrupted = spawn_worker(
            &root,
            "RUSTOK_OWNER_PUBLICATION_WORKER",
            "worker-interrupted",
            signing,
        );
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            assert!(
                interrupted.0.try_wait().unwrap().is_none(),
                "validation worker exited before admission"
            );
            if count(&db, "SELECT count(*) AS count FROM registry_publication_evidence WHERE request_id=$1 AND authority='platform_admission'", vec![request_id.clone().into()]).await == 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker never committed external admission"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        drop(interrupted);
        let crashed = snapshot(&owner, &request_id, reviewer).await;
        assert_eq!(crashed.request.status, "validating");
        assert_eq!(
            crashed.next_action,
            Some(rustok_modules::ModuleGovernancePublishRequestNextAction::PollStatus)
        );
        assert_eq!(
            owner.published_artifact_contracts().await.unwrap(),
            previous_catalog
        );
        db.execute_unprepared("DROP TRIGGER fixture_interrupt_validation_settlement ON registry_validation_jobs; DROP FUNCTION fixture_interrupt_validation_settlement()").await.unwrap();

        // Advance the age of the existing claim on the disposable database only.
        // Prove that the original database guard rejects this mutation, temporarily
        // disable that single test-fixture guard, and restore it atomically.
        let expiry = "UPDATE registry_validation_jobs SET started_at=clock_timestamp()-INTERVAL '16 minutes' WHERE status='running'";
        assert!(db.execute_unprepared(expiry).await.is_err());
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(
            "ALTER TABLE registry_validation_jobs DISABLE TRIGGER registry_validation_job_claim_guard",
        )
        .await
        .unwrap();
        tx.execute_unprepared(expiry).await.unwrap();
        tx.execute_unprepared(
            "ALTER TABLE registry_validation_jobs ENABLE TRIGGER registry_validation_job_claim_guard",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let expired = snapshot(&owner, &request_id, reviewer).await;
        assert_eq!(
            expired.next_action,
            Some(rustok_modules::ModuleGovernancePublishRequestNextAction::StageExternalPrebuilt)
        );
        assert_eq!(
            owner
                .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
                    request_id: request_id.clone(),
                    expected_revision: expired.request.revision,
                    context: context(author, None),
                    actor_principal: principal(author),
                    actor_can_manage_modules: false,
                    allow_rejected_retry: false,
                })
                .await,
            Err(rustok_modules::ModuleGovernanceError::PublishRequestMissingExternalPrebuiltStage)
        );
        let mut restage = stage;
        restage.expected_revision = expired.request.revision;
        restage.context = context(operator, None);
        let recovered_stage = owner.stage_external_prebuilt(restage).await.unwrap();
        assert_eq!(
            recovered_stage.attachment_revision,
            staged.attachment_revision
        );
        assert_ne!(recovered_stage.stage_revision, staged.stage_revision);
        let restaged = snapshot(&owner, &request_id, author).await;
        assert_eq!(
            restaged.next_action,
            Some(rustok_modules::ModuleGovernancePublishRequestNextAction::TriggerValidation)
        );
        let recovered_job = owner
            .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
                request_id: request_id.clone(),
                expected_revision: restaged.request.revision,
                context: context(author, None),
                actor_principal: principal(author),
                actor_can_manage_modules: false,
                allow_rejected_retry: false,
            })
            .await
            .unwrap();
        assert!(recovered_job.queued);
        assert_ne!(recovered_job.validation_job_id, retry.validation_job_id);
        let mut allowed = spawn_worker(
            &root,
            "RUSTOK_OWNER_PUBLICATION_WORKER",
            "worker-authorized",
            signing,
        );
        let approved = wait_status(&owner, &request_id, reviewer, &mut allowed, "approved").await;
        assert!(!approved.approval_override_required);
        assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_publication_evidence WHERE request_id=$1 AND authority='platform_admission'", vec![request_id.clone().into()]).await, 2);
        assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_validation_jobs WHERE request_id=$1 AND status='failed' AND last_error='validation_worker_lease_expired'", vec![request_id.clone().into()]).await, 1);
        let recovered_admission = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT admission_digest FROM registry_publish_platform_admissions WHERE request_id=$1 AND stage_revision=$2",
            vec![request_id.clone().into(), recovered_stage.stage_revision.into()],
        )).await.unwrap().unwrap().try_get::<String>("", "admission_digest").unwrap();

        assert_eq!(
            owner.published_artifact_contracts().await.unwrap(),
            previous_catalog
        );
        assert!(
            owner
                .publish_request(publish_command(
                    &request_id,
                    approved.request.revision,
                    author,
                    author
                ))
                .await
                .is_err()
        );
        let publish = publish_command(&request_id, approved.request.revision, author, reviewer);
        let decision = owner.publish_request(publish.clone()).await.unwrap();
        assert_eq!(decision.resulting_status, "published");
        assert_eq!(owner.publish_request(publish).await.unwrap(), decision);
        drop(allowed);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) AS count FROM module_build_requests",
                vec![]
            )
            .await,
            0
        );
        assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_publication_evidence WHERE request_id=$1 AND authority='build_service_attestation'", vec![request_id.clone().into()]).await, 0);
        assert_eq!(count(&db, "SELECT count(*) AS count FROM registry_governance_events WHERE request_id=$1 AND event_type='release_published'", vec![request_id.into()]).await, 1);
        let reopened =
            ModuleControlPlane::new(Database::connect(db_url.clone()).await.unwrap()).publication();
        let contracts = reopened.published_artifact_contracts().await.unwrap();
        assert_eq!(contracts.len(), index + 1);
        assert!(
            previous_catalog
                .iter()
                .all(|prior| contracts.contains(prior))
        );
        let contract = contracts
            .iter()
            .find(|contract| contract.descriptor.version == version)
            .unwrap();
        assert_eq!(contract.descriptor, descriptor);
        assert_eq!(
            contract.artifact.origin,
            ModuleMarketplaceArtifactOrigin::ExternalPrebuilt
        );
        assert_eq!(
            contract.artifact.runtime_kind,
            ModuleMarketplaceRuntimeKind::WasmComponent
        );
        assert_eq!(contract.artifact.source_digest, source_digest);
        assert_eq!(contract.artifact.registry_id, "fixture-external-registry");
        assert_eq!(
            contract.artifact.descriptor_digest,
            identity.descriptor_digest
        );
        assert_eq!(contract.artifact.payload_digest, payload_digest);
        assert_eq!(
            contract.artifact.oci_manifest_digest,
            identity.reference.digest
        );
        assert_eq!(contract.artifact.repository, identity.reference.repository);
        assert_eq!(contract.artifact.evidence.len(), 5);
        assert_eq!(
            contract
                .artifact
                .evidence
                .iter()
                .find(|fact| fact.kind == ModuleMarketplaceEvidenceKind::PlatformAdmission)
                .unwrap()
                .digest,
            format!("sha256:{recovered_admission}")
        );
        for kind in [
            ModuleMarketplaceEvidenceKind::AuthorSignature,
            ModuleMarketplaceEvidenceKind::Sbom,
            ModuleMarketplaceEvidenceKind::Provenance,
            ModuleMarketplaceEvidenceKind::PlatformAdmission,
            ModuleMarketplaceEvidenceKind::MarketplaceApproval,
        ] {
            assert_eq!(
                contract
                    .artifact
                    .evidence
                    .iter()
                    .filter(|e| e.kind == kind)
                    .count(),
                1
            );
        }
        publications.push((publication.artifact, publication.signature_manifest));
    }
    // The optional server ingress mode consumes this actual catalog on the
    // untouched database and initializes the real compiled Core composition.
    // The standalone owner fixture uses its own synthetic native snapshot.
    if std::env::var_os("RUSTOK_OWNER_SERVER_INGRESS").is_none() {
        verify_published_wasm(&root, &db, "fixture-external-registry", &publications).await;
    }
    write_publications(&root, publications);
}
