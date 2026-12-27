//! Mounted platform-built owner publication. The isolated test environment supplies
//! a local supervisor and a verified, unpublished SDK candidate; it is not
//! evidence that a deployed gVisor/Kata provider or crates.io release is approved.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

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
const VERSION: &str = "1.0.0";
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
    let rendered = rustok_module_template::render(&rustok_module_template::ModuleTemplateInput {
        slug: SLUG.into(),
        version: VERSION.into(),
        display_name: "Owner Platform Fixture".into(),
    })
    .unwrap();
    fs::create_dir(&source).unwrap();
    for file in rendered.files() {
        let path = source.join(file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &file.contents).unwrap();
    }
}

#[tokio::test]
#[ignore = "called by local test launcher on the exact compiled component"]
async fn execute_platform_scenario() {
    let source = env_path("RUSTOK_MODULE_BUILD_SOURCE_DIR");
    let output = env_path("RUSTOK_MODULE_BUILD_OUTPUT_DIR");
    let scenario = LocalSandboxScenario::parse(&fs::read(source.join(SCENARIO)).unwrap()).unwrap();
    let bytes = fs::read(output.join("component.wasm")).unwrap();
    let component_digest = digest(&bytes);
    let harness = LocalSandboxHarness::wasm_component().unwrap();
    scenario.configure(&harness.fixtures()).unwrap();
    let context = SandboxContext::new(ExecutionPhase::Test);
    let result = harness
        .execute(SandboxRequest {
            subject: SandboxSubject::ModuleArtifact {
                installation_id: context.execution_id,
                slug: SLUG.into(),
                version: VERSION.into(),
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
    for args in [
        vec![
            "genpkey",
            "-algorithm",
            "ED25519",
            "-out",
            key.to_str().unwrap(),
        ],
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
    fs::remove_file(key).unwrap();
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

#[tokio::test]
#[ignore = "requires migrated disposable PostgreSQL, real mTLS build and verifier workers, local test launcher, HTTPS OCI and Vault Transit"]
async fn platform_built_owner_publication_recovers_worker_reply_and_requires_separate_authority() {
    let root = env_path("RUSTOK_KMS_PUBLICATION_FIXTURE");
    let source = env_path("RUSTOK_PLATFORM_FIXTURE_SOURCE");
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
    let archive = ModuleAuthoringSourceArchiveBuilder::new()
        .unwrap()
        .prepare(&source, &root.join("platform-source.tar"))
        .unwrap();
    let scenario = LocalSandboxScenario::parse(&fs::read(source.join(SCENARIO)).unwrap()).unwrap();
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
        expected_version: VERSION.into(),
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
    assert!(
        owner
            .published_artifact_contracts()
            .await
            .unwrap()
            .is_empty()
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
        assert_eq!(count(&db, "SELECT count(*) AS count FROM sys_events WHERE CAST(tenant_id AS TEXT)=$1 AND event_type=$2", vec![tenant.to_string().into(),event_type.into()]).await, 2);
    }

    let publish_intent = ModuleAuthoringPublishCommand {
        context: context(author, Some(tenant)),
        build_request_id: built.request_id,
        slug: SLUG.into(),
        version: VERSION.into(),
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
            source_manifest: fs::read_to_string(source.join(MODULE_ARTIFACT_SOURCE_MANIFEST_FILE))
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
        version: VERSION.into(),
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
        actor_can_manage_modules: true,
    };
    let mut unauthorized = create.clone();
    unauthorized.actor_can_manage_modules = false;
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
    assert!(
        owner
            .published_artifact_contracts()
            .await
            .unwrap()
            .is_empty()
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
    let approved = wait_status(&owner, &request_id, reviewer, &mut validation, "approved").await;
    assert!(!approved.approval_override_required);
    assert!(
        owner
            .published_artifact_contracts()
            .await
            .unwrap()
            .is_empty()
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
    let reopened = ModuleControlPlane::new(Database::connect(db_url).await.unwrap()).publication();
    let contracts = reopened.published_artifact_contracts().await.unwrap();
    assert_eq!(contracts.len(), 1);
    let contract = &contracts[0];
    assert_eq!(contract.descriptor.slug, SLUG);
    assert_eq!(contract.descriptor.version, VERSION);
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
    let references: Vec<OciArtifactReference> = vec![
        publication.artifact.clone(),
        publication.signature_manifest.clone(),
    ];
    fs::write(
        root.join("owner-published.json"),
        serde_json::to_vec(&references).unwrap(),
    )
    .unwrap();
}
