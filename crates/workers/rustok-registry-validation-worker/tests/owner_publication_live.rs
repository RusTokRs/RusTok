//! Actual registry owner lifecycle: no seeded request, stage, evidence, job,
//! release or catalog rows. The fixture supplies the reviewed-source host fact
//! at the Alloy boundary, runs the real capability-free Rhai smoke, and uses
//! separate author, validation-worker and marketplace-reviewer identities.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "support/published_lifecycle.rs"]
mod published_lifecycle;

use rustok_modules::{
    ALLOY_PUBLICATION_SMOKE_TEST_PATH, ArtifactModuleKind, ArtifactPayloadKind,
    MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION, ModuleAlloyAuthoredStageCommand,
    ModuleArtifactDescriptor, ModuleAuthorSignatureEvidenceCommand, ModuleCommandContext,
    ModuleControlPlane, ModuleGovernanceActorContext, ModuleGovernancePublishRequestStatusSnapshot,
    ModuleMarketplaceArtifactOrigin, ModuleMarketplaceEvidenceKind, ModuleMarketplaceRuntimeKind,
    ModulePublicationArtifactOrigin, ModulePublishArtifactAttachCommand,
    ModulePublishRequestCreateCommand, ModulePublishRequestPublicationCommand,
    ModuleValidationJobEnqueueCommand, OciArtifactReference, SeaOrmModuleGovernanceService,
    alloy_publication_smoke_scenario_digest,
};
use rustok_sandbox::{
    CapabilityBrokerRouter, ExecutionPhase, ExecutorRegistry, RHAI_SANDBOX_RUNTIME_ABI,
    RHAI_WORKSPACE_MEDIA_TYPE, RhaiBindingInput, RhaiBindingOutput, RhaiWorkspace,
    RhaiWorkspaceFile, RhaiWorkspaceFileKind, SandboxContext, SandboxExecutorKind, SandboxPayload,
    SandboxPolicy, SandboxRequest, SandboxRuntime, SandboxSubject, rhai::RhaiExecutor,
};
use rustok_storage::{StorageConfig, StorageRuntime};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn principal(actor: Uuid) -> Value {
    json!({"kind":"user","user_id":actor,"subject":format!("user:{actor}")})
}

fn context(actor: Uuid, tenant_id: Option<Uuid>) -> ModuleCommandContext {
    let id = Uuid::new_v4();
    ModuleCommandContext {
        actor_id: actor,
        tenant_id,
        trace_id: format!("test:live-registry:{id}"),
        correlation_id: id,
        idempotency_key: id,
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

fn run(program: &str, args: &[&str]) {
    assert!(
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success(),
        "fixture command failed: {program}"
    );
}

// Separate, real local author signature. The owner only consumes the trusted
// host's immutable author-signature fact; this does not claim a production
// author PKI or Alloy review-service execution.
fn author_signature(root: &Path, slug: &str, bytes: &[u8]) -> String {
    let directory = root.join(slug);
    fs::create_dir(&directory).unwrap();
    let path = |name: &str| directory.join(name).to_string_lossy().into_owned();
    let key = path("author.key");
    let public = path("author.pub");
    let input = path("workspace.json");
    let signature = path("author.sig");
    fs::write(&input, bytes).unwrap();
    run(
        "openssl",
        &["genpkey", "-algorithm", "ED25519", "-out", &key],
    );
    run(
        "openssl",
        &["pkey", "-in", &key, "-pubout", "-out", &public],
    );
    run(
        "openssl",
        &[
            "pkeyutl", "-sign", "-inkey", &key, "-rawin", "-in", &input, "-out", &signature,
        ],
    );
    run(
        "openssl",
        &[
            "pkeyutl", "-verify", "-pubin", "-inkey", &public, "-rawin", "-in", &input, "-sigfile",
            &signature,
        ],
    );
    fs::remove_file(key).unwrap();
    hex::encode(Sha256::digest(fs::read(signature).unwrap()))
}

struct Staged {
    request_id: String,
    slug: String,
    author: Uuid,
    reviewer: Uuid,
    descriptor: ModuleArtifactDescriptor,
    source_digest: String,
    initial_job: String,
}

async fn stage(
    root: &Path,
    owner: &SeaOrmModuleGovernanceService,
    storage: &StorageRuntime,
    slug: &str,
    version: &str,
    author: Uuid,
    parent_release: Option<rustok_modules::ArtifactReleaseRef>,
) -> Staged {
    let reviewer = Uuid::new_v4();
    let tenant = Uuid::new_v4();
    let script = Uuid::new_v4();
    let mut workspace = RhaiWorkspace::single_source(format!(
        "// {slug} {version}\n#{{ version: \"{version}\" }}"
    ));
    workspace.files.push(RhaiWorkspaceFile {
        path: ALLOY_PUBLICATION_SMOKE_TEST_PATH.into(),
        kind: RhaiWorkspaceFileKind::Test,
        contents: "true".into(),
    });
    let bytes = workspace.canonical_bytes().unwrap();
    let source_digest = workspace.digest().unwrap();
    assert_eq!(source_digest, digest(&bytes));
    let schema = json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object"});
    let schema_digest = rustok_modules::canonical_schema_digest(&schema);
    let permission = format!("{slug}.read");
    let descriptor: ModuleArtifactDescriptor = serde_json::from_value(json!({
        "schema_version":MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
        "slug":slug,"version":version,"payload_kind":ArtifactPayloadKind::Rhai,
        "module_kind":ArtifactModuleKind::Optional,"runtime_abi":RHAI_SANDBOX_RUNTIME_ABI,
        "platform_compatibility":"*","entrypoint":workspace.entrypoint,
        "artifact_digest":source_digest,
        "schema_documents":[{"digest":schema_digest,"document":schema}],
        "permissions":[{"key":permission,"localizations":[{"locale":"en","label":"Read","description":"Read fixture"}]}],
        "bindings":[{"id":format!("{slug}.smoke"),"kind":"activation_smoke","entrypoint":workspace.entrypoint,
            "input_schema_digest":schema_digest,"output_schema_digest":schema_digest,
            "permission":permission,"idempotency":"none","limit_profile":"standard","capabilities":[],"event_topics":[]}]
    }))
    .unwrap();
    descriptor.validate().unwrap();
    let mut executors = ExecutorRegistry::new();
    executors.register_in_process(RhaiExecutor::new()).unwrap();
    let runtime = SandboxRuntime::new(executors, Arc::new(CapabilityBrokerRouter::new()));
    let stage_context = context(author, Some(tenant));
    let mut smoke_context = SandboxContext::new(ExecutionPhase::Test);
    smoke_context.execution_id = stage_context.idempotency_key;
    smoke_context.tenant_id = Some(tenant);
    smoke_context.actor_id = Some(author.to_string());
    let mut policy = SandboxPolicy::default();
    policy.limits.wall_clock_ms = 1_000;
    let policy_digest = digest(&serde_json::to_vec(&policy).unwrap());
    let smoke = runtime
        .execute(SandboxRequest {
            subject: SandboxSubject::AlloyDraft {
                draft_id: script,
                revision: 1,
            },
            context: smoke_context,
            payload: SandboxPayload {
                executor: SandboxExecutorKind::Rhai,
                media_type: RHAI_WORKSPACE_MEDIA_TYPE.into(),
                digest: source_digest.clone(),
                runtime_abi: RHAI_SANDBOX_RUNTIME_ABI.into(),
                entrypoint: ALLOY_PUBLICATION_SMOKE_TEST_PATH.into(),
                bytes: bytes.clone(),
            },
            input: serde_json::to_value(RhaiBindingInput::new(Value::Null)).unwrap(),
            rhai_scope: None,
            policy,
        })
        .await
        .unwrap();
    assert_eq!(
        RhaiBindingOutput::decode(smoke.output).unwrap().output,
        json!(true)
    );
    assert_eq!(smoke.metrics.capability_calls, 0);
    let fixture_name = format!("{slug}-{version}");
    let signature_digest = author_signature(root, &fixture_name, &bytes);
    // A reviewed-source host fact is supplied at the registry-owner entrypoint,
    // not filled into storage behind its command/receipt fences.
    let review = json!({"script_id":script,"tenant_id":tenant,"source_digest":source_digest,"source_revision":1,"reviewer":reviewer,"decision":"approved","policy":"fixture-review"});
    let review_bytes = serde_json::to_vec(&review).unwrap();
    fs::write(root.join(&fixture_name).join("review.json"), &review_bytes).unwrap();
    let create = ModulePublishRequestCreateCommand {
        slug: slug.into(),
        version: version.into(),
        crate_name: slug.replace('_', "-"),
        default_locale: "en-US".into(),
        ownership: "third_party".into(),
        trust_level: "reviewed".into(),
        license: "MIT".into(),
        entry_type: Some("sandboxed".into()),
        artifact_origin: ModulePublicationArtifactOrigin::AlloyAuthored,
        marketplace: json!({"category":"utilities","tags":[]}),
        ui_packages: json!({"admin":null,"storefront":null}),
        name: format!("Live {slug}"),
        description: "A disposable reviewed Rhai workspace for real registry publication evidence."
            .into(),
        context: context(author, None),
        actor_principal: principal(author),
        actor_can_manage_modules: true,
    };
    let request_id = owner.create_publish_request(create.clone()).await.unwrap();
    assert_eq!(
        owner.create_publish_request(create).await.unwrap(),
        request_id
    );
    let draft = snapshot(owner, &request_id, author).await;
    assert_eq!(draft.request.status, "draft");
    let attach = ModulePublishArtifactAttachCommand {
        request_id: request_id.clone(),
        expected_revision: draft.request.revision,
        context: context(author, None),
        actor_principal: principal(author),
        actor_can_manage_modules: false,
        checksum_sha256: source_digest.strip_prefix("sha256:").unwrap().into(),
        artifact_size: bytes.len() as i64,
        content_type: RHAI_WORKSPACE_MEDIA_TYPE.into(),
    };
    let attached = owner
        .upload_publish_artifact_bytes(attach.clone(), storage, bytes.clone().into())
        .await
        .unwrap();
    assert_eq!(
        owner
            .upload_publish_artifact_bytes(attach, storage, bytes.into())
            .await
            .unwrap(),
        attached
    );
    let submitted = snapshot(owner, &request_id, author).await;
    assert_eq!(submitted.request.status, "submitted");
    assert_eq!(
        submitted.attachment_revision,
        Some(attached.attachment_revision)
    );
    let command = ModuleAlloyAuthoredStageCommand {
        request_id: request_id.clone(),
        expected_revision: submitted.request.revision,
        context: stage_context,
        actor_can_manage_modules: false,
        alloy_tenant_id: tenant,
        alloy_script_id: script,
        artifact_digest: source_digest.clone(),
        source_digest: source_digest.clone(),
        source_revision: 1,
        descriptor: descriptor.clone(),
        parent_release,
        review_reference: format!("fixture://review/{fixture_name}"),
        review_digest: digest(&review_bytes),
        review_policy_revision: "fixture-review".into(),
        reviewed_by_principal: principal(reviewer),
        sandbox_execution_id: smoke.execution_id,
        sandbox_test_path: ALLOY_PUBLICATION_SMOKE_TEST_PATH.into(),
        sandbox_scenario_digest: alloy_publication_smoke_scenario_digest(),
        sandbox_executor: "rhai".into(),
        sandbox_runtime_abi: RHAI_SANDBOX_RUNTIME_ABI.into(),
        sandbox_policy_digest: policy_digest,
        sandbox_capability_grants: 0,
        actor_principal: principal(author),
    };
    let staged = owner.stage_alloy_authored(command.clone()).await.unwrap();
    let replay = owner.stage_alloy_authored(command).await.unwrap();
    assert_eq!(replay.staging_id, staged.staging_id);
    assert!(!replay.created);
    let author_evidence = ModuleAuthorSignatureEvidenceCommand {
        request_id: request_id.clone(),
        expected_revision: staged.request_revision,
        context: context(author, None),
        actor_can_manage_modules: false,
        evidence_reference: format!("fixture://author/{fixture_name}/signature"),
        signature_digest_sha256: signature_digest,
        signer_identity: format!("fixture-author:{author}"),
        policy_revision: "fixture-author-ed25519".into(),
        actor_principal: principal(author),
    };
    let signed = owner
        .record_author_signature_evidence(author_evidence.clone())
        .await
        .unwrap();
    let signature_replay = owner
        .record_author_signature_evidence(author_evidence)
        .await
        .unwrap();
    assert_eq!(signature_replay.request_revision, signed.request_revision);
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
    Staged {
        request_id,
        slug: slug.into(),
        author,
        reviewer,
        descriptor,
        source_digest,
        initial_job: queued.validation_job_id.unwrap(),
    }
}

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        // Disposable child; retain ownership and reap before shutting down the fixture.
        if self.0.try_wait().expect("worker process status").is_none() {
            self.0.kill().expect("stop fixture worker");
        }
        self.0.wait().expect("reap fixture worker");
    }
}

fn worker(root: &Path, denied: bool) -> Worker {
    let label = if denied { "denied" } else { "authorized" };
    let signing_env = root.join(if denied {
        "denied-env.json"
    } else {
        "signer-env.json"
    });
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join(format!("worker-{label}.log")))
        .unwrap();
    let child = Command::new(std::env::var_os("RUSTOK_OWNER_PUBLICATION_WORKER").unwrap())
        .env(
            "RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_ENV_FILE",
            signing_env,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();
    Worker(child)
}

async fn settled(
    owner: &SeaOrmModuleGovernanceService,
    staged: &Staged,
    worker: &mut Worker,
    expected: &str,
) -> ModuleGovernancePublishRequestStatusSnapshot {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        assert!(
            worker.0.try_wait().unwrap().is_none(),
            "registry validation worker exited before durable settlement"
        );
        let state = snapshot(owner, &staged.request_id, staged.reviewer).await;
        if matches!(state.request.status.as_str(), "approved" | "rejected") {
            assert_eq!(
                state.request.status, expected,
                "owner validation errors: {:?}",
                state.request.errors
            );
            return state;
        }
        assert!(
            Instant::now() < deadline,
            "owner job did not settle: {:?}",
            state.request
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn publish_command(staged: &Staged, revision: i64) -> ModulePublishRequestPublicationCommand {
    ModulePublishRequestPublicationCommand {
        request_id: staged.request_id.clone(),
        expected_revision: revision,
        context: context(staged.reviewer, None),
        actor_principal: principal(staged.reviewer),
        actor_can_manage_modules: true,
        expected_publisher_id: staged.author.to_string(),
        reason: None,
        reason_code: None,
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

async fn publication_evidence_count(
    db: &DatabaseConnection,
    request_id: &str,
    authority: &str,
) -> i64 {
    count(db,"SELECT count(*) AS count FROM registry_publication_evidence WHERE request_id=$1 AND authority=$2",vec![request_id.into(),authority.into()]).await
}

async fn publish(
    owner: &SeaOrmModuleGovernanceService,
    db: &DatabaseConnection,
    staged: &Staged,
    state: &ModuleGovernancePublishRequestStatusSnapshot,
    registry: &str,
) -> OciArtifactReference {
    assert!(!state.approval_override_required);
    assert!(
        state
            .validation_stages
            .iter()
            .any(|stage| stage.key == "security_policy_review" && stage.status == "passed")
    );
    let mut self_approval = publish_command(staged, state.request.revision);
    self_approval.context = context(staged.author, None);
    self_approval.actor_principal = principal(staged.author);
    assert!(owner.publish_request(self_approval).await.is_err());
    let command = publish_command(staged, state.request.revision);
    let result = owner.publish_request(command.clone()).await.unwrap();
    assert_eq!(result.resulting_status, "published");
    assert_eq!(owner.publish_request(command).await.unwrap(), result);
    assert_eq!(
        snapshot(owner, &staged.request_id, staged.reviewer)
            .await
            .request
            .revision,
        result.resulting_revision
    );
    assert_eq!(
        publication_evidence_count(db, &staged.request_id, "author_signature").await,
        1
    );
    assert_eq!(
        publication_evidence_count(db, &staged.request_id, "platform_admission").await,
        1
    );
    assert_eq!(
        publication_evidence_count(db, &staged.request_id, "marketplace_approval").await,
        1
    );
    assert_eq!(
        publication_evidence_count(db, &staged.request_id, "build_service_attestation").await,
        0
    );
    assert_eq!(count(db,"SELECT count(*) AS count FROM registry_governance_events WHERE request_id=$1 AND event_type='release_published'",vec![staged.request_id.clone().into()]).await,1);
    let contract = owner
        .published_artifact_contracts()
        .await
        .unwrap()
        .into_iter()
        .find(|contract| {
            contract.descriptor.slug == staged.slug
                && contract.descriptor.version == staged.descriptor.version
        })
        .unwrap();
    assert_eq!(contract.descriptor, staged.descriptor);
    assert_eq!(contract.artifact.payload_digest, staged.source_digest);
    assert_eq!(contract.artifact.source_digest, staged.source_digest);
    assert_eq!(contract.payload_media_type, RHAI_WORKSPACE_MEDIA_TYPE);
    assert_eq!(contract.artifact.registry_id, "fixture-registry");
    assert_eq!(
        contract.artifact.descriptor_digest,
        rustok_modules::canonical_artifact_descriptor_digest(&staged.descriptor)
    );
    assert_eq!(
        contract.artifact.origin,
        ModuleMarketplaceArtifactOrigin::AlloyAuthored
    );
    assert_eq!(
        contract.artifact.runtime_kind,
        ModuleMarketplaceRuntimeKind::Rhai
    );
    assert_eq!(contract.artifact.evidence.len(), 5);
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
                .filter(|entry| entry.kind == kind)
                .count(),
            1
        );
    }
    OciArtifactReference {
        registry: registry.into(),
        repository: contract.artifact.repository,
        digest: contract.artifact.oci_manifest_digest,
    }
}

#[tokio::test]
#[ignore = "requires disposable migrated PostgreSQL, mTLS verifier, TLS OCI registry and Vault Transit"]
async fn owner_publication_lifecycle_recovers_denied_kms_and_rolls_back_without_catalog_seed() {
    let root = PathBuf::from(std::env::var_os("RUSTOK_KMS_PUBLICATION_FIXTURE").unwrap());
    let database_url = std::env::var("RUSTOK_REGISTRY_VALIDATION_DATABASE_URL").unwrap();
    let db = Database::connect(database_url.clone()).await.unwrap();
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
    let registry = fixture["target"]["registry"].as_str().unwrap();
    let mut storage_config = StorageConfig::default();
    storage_config.bind_local_base_dir(layout.storage());
    let storage = StorageRuntime::from_config(&storage_config).await.unwrap();
    let first = stage(
        &root,
        &owner,
        &storage,
        "owner_kms_module",
        "1.0.0",
        Uuid::new_v4(),
        None,
    )
    .await;
    let pending = snapshot(&owner, &first.request_id, first.reviewer).await;
    assert!(
        owner
            .publish_request(publish_command(&first, pending.request.revision))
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
    let mut good = worker(&root, false);
    let approved = settled(&owner, &first, &mut good, "approved").await;
    assert!(
        owner
            .published_artifact_contracts()
            .await
            .unwrap()
            .is_empty()
    );
    let first_reference = publish(&owner, &db, &first, &approved, registry).await;
    drop(good);
    let second = stage(
        &root,
        &owner,
        &storage,
        &first.slug,
        "2.0.0",
        first.author,
        Some(rustok_modules::ArtifactReleaseRef {
            slug: first.slug.clone(),
            version: first.descriptor.version.clone(),
            digest: first.source_digest.clone(),
        }),
    )
    .await;
    let mut denied = worker(&root, true);
    let rejected = settled(&owner, &second, &mut denied, "rejected").await;
    assert!(
        owner
            .publish_request(publish_command(&second, rejected.request.revision))
            .await
            .is_err()
    );
    assert_eq!(
        publication_evidence_count(&db, &second.request_id, "platform_admission").await,
        0
    );
    assert_eq!(
        publication_evidence_count(&db, &second.request_id, "marketplace_approval").await,
        0
    );
    let remaining = owner.published_artifact_contracts().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].descriptor, first.descriptor);
    assert_eq!(
        remaining[0].artifact.oci_manifest_digest,
        first_reference.digest
    );
    drop(denied);
    let unrelated = Uuid::new_v4();
    assert!(
        owner
            .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
                request_id: second.request_id.clone(),
                expected_revision: rejected.request.revision,
                context: context(unrelated, None),
                actor_principal: principal(unrelated),
                actor_can_manage_modules: false,
                allow_rejected_retry: true,
            })
            .await
            .is_err()
    );
    let retry = owner
        .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
            request_id: second.request_id.clone(),
            expected_revision: rejected.request.revision,
            context: context(second.author, None),
            actor_principal: principal(second.author),
            actor_can_manage_modules: false,
            allow_rejected_retry: true,
        })
        .await
        .unwrap();
    assert!(retry.queued);
    assert_ne!(
        retry.validation_job_id.as_deref(),
        Some(second.initial_job.as_str())
    );
    let mut recovered = worker(&root, false);
    let approved = settled(&owner, &second, &mut recovered, "approved").await;
    let second_reference = publish(&owner, &db, &second, &approved, registry).await;
    assert_eq!(owner.published_artifact_contracts().await.unwrap().len(), 2);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) AS count FROM registry_validation_jobs WHERE request_id=$1",
            vec![second.request_id.clone().into()]
        )
        .await,
        2
    );
    drop(recovered);
    let reopened =
        ModuleControlPlane::new(Database::connect(database_url).await.unwrap()).publication();
    let releases = reopened.published_artifact_contracts().await.unwrap();
    assert_eq!(releases.len(), 2);
    for reference in [&first_reference, &second_reference] {
        assert!(releases.iter().any(
            |release| release.artifact.repository == reference.repository
                && release.artifact.oci_manifest_digest == reference.digest
        ));
    }
    let child = releases
        .iter()
        .find(|release| release.descriptor.version == "2.0.0")
        .unwrap();
    assert_eq!(
        child.lineage.parent_release,
        Some(rustok_modules::ArtifactReleaseRef {
            slug: first.slug.clone(),
            version: "1.0.0".into(),
            digest: first.source_digest.clone(),
        })
    );
    // No synthetic catalog rows: consume the two actual published versions.
    assert!(!root.join("pull.calls").exists());
    if std::env::var_os("RUSTOK_OWNER_SERVER_INGRESS").is_none() {
        let mut executors = ExecutorRegistry::new();
        executors.register_in_process(RhaiExecutor::new()).unwrap();
        published_lifecycle::verify(
            &root,
            &db,
            &first.slug,
            "fixture-registry",
            &[("1.0.0", &first_reference), ("2.0.0", &second_reference)],
            published_lifecycle::FixtureRuntime {
                pool_id: "fixture-rhai-in-process",
                runtime_abi: RHAI_SANDBOX_RUNTIME_ABI,
                sandbox: SandboxRuntime::new(executors, Arc::new(CapabilityBrokerRouter::new())),
                capability_routes: vec![],
            },
        )
        .await;
    }
    fs::write(
        root.join("owner-published.json"),
        serde_json::to_vec(&vec![first_reference, second_reference]).unwrap(),
    )
    .unwrap();
}
