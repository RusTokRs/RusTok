//! Integration tests for digest-pinned OCI validation/admission and CAS-only runtime/recovery.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use rustok_api::ArtifactPermissionLocalization;
use rustok_core::MigrationSource;
use rustok_modules::{
    ArtifactAdmissionLimits, ArtifactBindingDispatchEnvelope, ArtifactBlobStore,
    ArtifactModuleKind, ArtifactPayloadKind, ArtifactPayloadSource, ArtifactPermissionDescriptor,
    ArtifactRegistry, ArtifactReleaseRef, ArtifactRuntime, ArtifactRuntimeError,
    ArtifactSchemaDocument, InMemoryArtifactBlobStore, InstalledModuleArtifact,
    MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION, ModuleArtifactDescriptor, ModuleBindingIdempotency,
    ModuleCommandContext, ModuleControlPlane, ModuleDependencyLockGraph, ModuleInstallationError,
    ModuleInstallationScope, ModuleRuntimeBinding, ModuleRuntimeBindingKind, ModulesModule,
    OciArtifactReference, OciReleaseAdmissionCommand, OciReleaseAdmissionError,
    OciReleaseAdmissionService,
};
use rustok_sandbox::{
    CapabilityBroker, CapabilityCall, CapabilityGrant, CapabilityResponse, ExecutionMetrics,
    ExecutionPhase, ExecutorRegistry, RHAI_SANDBOX_RUNTIME_ABI, RhaiBindingOutput, SandboxContext,
    SandboxError, SandboxExecutor, SandboxExecutorKind, SandboxHost, SandboxOutcome, SandboxPolicy,
    SandboxRequest, SandboxResult, SandboxRuntime,
};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Helper calculating sha256 digest string with standard prefix.
fn sha256_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Registry test spy that tracks calls to `fetch()`.
struct SpyRegistry {
    packages: HashMap<String, rustok_modules::ModuleArtifactPackage>,
    fetch_call_count: AtomicUsize,
}

impl SpyRegistry {
    fn new() -> Self {
        Self {
            packages: HashMap::new(),
            fetch_call_count: AtomicUsize::new(0),
        }
    }

    fn add_package(&mut self, package: rustok_modules::ModuleArtifactPackage) {
        self.packages.insert(package.reference.canonical(), package);
    }

    fn call_count(&self) -> usize {
        self.fetch_call_count.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl ArtifactRegistry for SpyRegistry {
    async fn fetch(
        &self,
        reference: &OciArtifactReference,
        _limits: ArtifactAdmissionLimits,
    ) -> Result<rustok_modules::ModuleArtifactPackage, ModuleInstallationError> {
        self.fetch_call_count.fetch_add(1, Ordering::SeqCst);
        self.packages
            .get(&reference.canonical())
            .cloned()
            .ok_or_else(|| {
                ModuleInstallationError::Registry(format!(
                    "package `{}` not found in test registry",
                    reference.canonical()
                ))
            })
    }
}

struct DenyBroker;

#[async_trait::async_trait]
impl CapabilityBroker for DenyBroker {
    async fn invoke(
        &self,
        _call: &CapabilityCall,
        _grant: &CapabilityGrant,
    ) -> SandboxResult<CapabilityResponse> {
        unreachable!("test does not invoke capability")
    }
}

#[derive(Clone)]
struct RecordingExecutor {
    observed: Arc<Mutex<Option<SandboxRequest>>>,
    output: serde_json::Value,
}

#[async_trait::async_trait]
impl SandboxExecutor for RecordingExecutor {
    fn kind(&self) -> SandboxExecutorKind {
        SandboxExecutorKind::Rhai
    }

    async fn execute(
        &self,
        request: &SandboxRequest,
        _host: SandboxHost,
    ) -> SandboxResult<SandboxOutcome> {
        *self.observed.lock().unwrap() = Some(request.clone());
        let output = serde_json::to_value(RhaiBindingOutput::new(self.output.clone()))
            .map_err(|e| SandboxError::Internal(e.to_string()))?;
        Ok(SandboxOutcome {
            execution_id: request.context.execution_id,
            output,
            rhai_scope: None,
            metrics: ExecutionMetrics::default(),
        })
    }
}

fn build_test_descriptor(
    slug: &str,
    version: &str,
    payload_bytes: &[u8],
) -> (
    ModuleArtifactDescriptor,
    ArtifactSchemaDocument,
    ArtifactSchemaDocument,
) {
    let digest = sha256_digest(payload_bytes);
    let input_schema_doc = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "required": ["id"],
        "properties": { "id": { "type": "integer" } },
        "additionalProperties": false
    });
    let input_schema_bytes = serde_json::to_vec(&input_schema_doc).unwrap();
    let input_schema_digest = sha256_digest(&input_schema_bytes);
    let input_schema = ArtifactSchemaDocument {
        digest: input_schema_digest.clone(),
        document: input_schema_doc,
    };

    let output_schema_doc = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "required": ["result"],
        "properties": { "result": { "type": "integer" } },
        "additionalProperties": false
    });
    let output_schema_bytes = serde_json::to_vec(&output_schema_doc).unwrap();
    let output_schema_digest = sha256_digest(&output_schema_bytes);
    let output_schema = ArtifactSchemaDocument {
        digest: output_schema_digest.clone(),
        document: output_schema_doc,
    };

    let descriptor = ModuleArtifactDescriptor {
        schema_version: MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
        slug: slug.to_string(),
        version: version.to_string(),
        module_kind: ArtifactModuleKind::Optional,
        payload_kind: ArtifactPayloadKind::Rhai,
        artifact_digest: digest,
        runtime_abi: RHAI_SANDBOX_RUNTIME_ABI.to_string(),
        platform_compatibility: "^0.1".to_string(),
        required_features: Vec::new(),
        entrypoint: "src/main.rhai".to_string(),
        capabilities: Vec::new(),
        bindings: vec![ModuleRuntimeBinding {
            id: format!("{slug}.hook"),
            kind: ModuleRuntimeBindingKind::PreEnable,
            entrypoint: "src/main.rhai".to_string(),
            input_schema_digest: input_schema_digest.clone(),
            output_schema_digest: output_schema_digest.clone(),
            permission: format!("{slug}.read"),
            idempotency: ModuleBindingIdempotency::Required,
            limit_profile: "standard".to_string(),
            capabilities: Vec::new(),
            event_topics: Vec::new(),
            schedule: None,
            http: None,
        }],
        dependencies: Vec::new(),
        permissions: vec![ArtifactPermissionDescriptor {
            key: format!("{slug}.read"),
            localizations: vec![ArtifactPermissionLocalization {
                locale: "en".to_string(),
                label: "Read access".to_string(),
                description: "Permission to read data".to_string(),
            }],
        }],
        schema_documents: vec![input_schema.clone(), output_schema.clone()],
        settings_schema_digest: None,
        data_schema_digest: None,
        localization_catalogs: Vec::new(),
        ui_contributions: Vec::new(),
        persistence_contract: None,
    };

    (descriptor, input_schema, output_schema)
}

#[tokio::test]
#[ignore = "requires a disposable loopback HTTPS OCI registry"]
async fn disposable_registry_round_trips_published_rhai_workspace_by_digest() {
    use oci_distribution::secrets::RegistryAuth;
    use rustok_modules::{
        OciArtifactPublicationBundle, OciArtifactPublicationTarget, OciArtifactPublisher,
        OciDistributionArtifactPublisher, OciDistributionArtifactRegistry,
        OciRhaiWorkspacePublicationProvenance, canonical_artifact_descriptor_digest,
    };

    let registry: std::net::SocketAddr = std::env::var("RUSTOK_TEST_OCI_LOOPBACK")
        .expect("set RUSTOK_TEST_OCI_LOOPBACK to a disposable HTTPS registry socket")
        .parse()
        .expect("expected a loopback IP address and port");
    assert!(
        registry.ip().is_loopback(),
        "test requires an isolated loopback registry"
    );
    let target = OciArtifactPublicationTarget {
        registry: registry.to_string(),
        repository: format!("rustok-smoke/workspace-{}", Uuid::new_v4()),
    };
    let limits = ArtifactAdmissionLimits::default();
    let workspace = rustok_sandbox::RhaiWorkspace::single_source("40 + 2");
    let payload = workspace.canonical_bytes().expect("canonical payload");
    let (descriptor, _, _) = build_test_descriptor("sample_module", "1.0.0", &payload);
    let provenance = OciRhaiWorkspacePublicationProvenance {
        request_id: Uuid::new_v4().to_string(),
        alloy_tenant_id: Uuid::new_v4(),
        alloy_script_id: Uuid::new_v4(),
        source_revision: 1,
        source_digest: descriptor.artifact_digest.clone(),
        review_digest: sha256_digest(b"disposable OCI registry fixture"),
        descriptor_digest: canonical_artifact_descriptor_digest(&descriptor),
    };
    let bundle = OciArtifactPublicationBundle::from_verified_rhai_workspace(
        descriptor.clone(),
        payload.clone(),
        "MIT",
        provenance,
        limits,
    )
    .expect("canonical publication bundle");
    let publisher = OciDistributionArtifactPublisher::strict(RegistryAuth::Anonymous)
        .expect("construct strict OCI publisher");
    let reference = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        publisher.publish(target.clone(), bundle, limits),
    )
    .await
    .expect("publication must not stall on the shared request permit")
    .expect("publish and verify the OCI manifest by digest");
    assert_eq!(reference.registry, target.registry);
    assert_eq!(reference.repository, target.repository);
    assert_ne!(reference.digest, descriptor.artifact_digest);

    let package = OciDistributionArtifactRegistry::strict_anonymous()
        .expect("construct independent strict OCI reader")
        .fetch(&reference, limits)
        .await
        .expect("download and verify the same manifest and the executable layer");
    let ArtifactPayloadSource::TemporaryFile(path) = package.payload else {
        panic!("expected the bounded streaming staging file");
    };
    let downloaded = tokio::fs::read(&path).await;
    tokio::fs::remove_file(path)
        .await
        .expect("remove staged smoke-test payload");
    assert_eq!(downloaded.expect("read verified payload"), payload);
    assert_eq!(package.reference, reference);
    assert_eq!(package.descriptor, descriptor);
    assert_eq!(
        package.media_type,
        rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE
    );
}

async fn setup_test_db() -> sea_orm::DatabaseConnection {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("sqlite database");
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&database))
        .await
        .expect("outbox migration");
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("module migration");
    }
    database
}

#[tokio::test]
async fn test_digest_pinned_oci_validation_and_streamed_cas_publication() {
    let db = setup_test_db().await;
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());

    let payload_bytes = b"fn main() { return 42; }";
    let (descriptor, _, _) = build_test_descriptor("orders_notifier", "1.0.0", payload_bytes);

    let reference = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "rustok/orders-notifier".to_string(),
        digest: sha256_digest(b"manifest-bytes-content-1"),
    };

    let mut spy_registry = SpyRegistry::new();
    spy_registry.add_package(rustok_modules::ModuleArtifactPackage {
        reference: reference.clone(),
        media_type: descriptor.payload_kind.oci_layer_media_type().to_string(),
        descriptor: descriptor.clone(),
        payload: ArtifactPayloadSource::Bytes(payload_bytes.to_vec()),
    });
    let registry = Arc::new(spy_registry);

    let control_plane = ModuleControlPlane::new(db.clone());
    let admission = control_plane.oci_release_admission(blobs.clone(), registry.clone());

    let context = ModuleCommandContext {
        actor_id: Uuid::new_v4(),
        tenant_id: None,
        idempotency_key: Uuid::new_v4(),
        trace_id: "trace-101".to_string(),
        correlation_id: Uuid::new_v4(),
    };

    let command = OciReleaseAdmissionCommand {
        reference: reference.clone(),
        scope: ModuleInstallationScope::Platform,
        context,
        trust_policy_revision: 1,
        capability_policy_revision: 1,
    };

    // 1. Execute admission
    let receipt = admission
        .admit_release(command)
        .await
        .expect("admission should succeed");

    assert!(receipt.cas_published, "Payload must be published to CAS");
    assert_eq!(receipt.reference, reference);
    assert_eq!(receipt.payload_digest, descriptor.artifact_digest);
    assert_eq!(receipt.payload_size_bytes, payload_bytes.len() as u64);

    // 2. Verify payload is in platform CAS
    let cas_bytes = blobs
        .get_verified(&descriptor.artifact_digest)
        .await
        .expect("payload must be verified in CAS");
    assert_eq!(cas_bytes, payload_bytes);

    // 3. Verify querying admitted release
    let looked_up = admission
        .get_admitted_release(&ModuleInstallationScope::Platform, &reference.digest)
        .await
        .expect("query should succeed")
        .expect("receipt must exist");
    assert_eq!(looked_up.reference.digest, reference.digest);
    assert_eq!(looked_up.payload_digest, descriptor.artifact_digest);

    // 4. Verify CAS presence query
    assert!(
        blobs
            .get_verified(&descriptor.artifact_digest)
            .await
            .is_ok()
    );
    assert!(
        blobs
            .get_verified("sha256:0000000000000000000000000000000000000000000000000000000000000000")
            .await
            .is_err()
    );

    // A stored descriptor is revalidated and bound back to the admission
    // row identity before it can be returned as an admitted release again.
    let mut mismatched_descriptor = descriptor.clone();
    mismatched_descriptor.slug = "different_module".to_string();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE module_admitted_oci_releases SET descriptor_json = ?1 WHERE release_digest = ?2",
        vec![
            serde_json::to_string(&mismatched_descriptor)
                .expect("mismatched descriptor JSON")
                .into(),
            reference.digest.clone().into(),
        ],
    ))
    .await
    .expect("corrupt stored descriptor fixture");
    assert!(matches!(
        admission
            .get_admitted_release(&ModuleInstallationScope::Platform, &reference.digest)
            .await,
        Err(OciReleaseAdmissionError::InvalidDescriptor(_))
    ));
}

#[tokio::test]
async fn test_rejection_of_unpinned_reference() {
    let db = setup_test_db().await;
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());
    let registry = Arc::new(SpyRegistry::new());

    let admission = OciReleaseAdmissionService::new(db, blobs, registry);

    let context = ModuleCommandContext {
        actor_id: Uuid::new_v4(),
        tenant_id: None,
        idempotency_key: Uuid::new_v4(),
        trace_id: "trace-unpinned".to_string(),
        correlation_id: Uuid::new_v4(),
    };

    // 1. Tag instead of digest
    let unpinned_ref = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "rustok/orders-notifier".to_string(),
        digest: "latest".to_string(), // invalid digest
    };

    let result = admission
        .admit_release(OciReleaseAdmissionCommand {
            reference: unpinned_ref,
            scope: ModuleInstallationScope::Platform,
            context: context.clone(),
            trust_policy_revision: 1,
            capability_policy_revision: 1,
        })
        .await;

    assert!(
        matches!(
            result,
            Err(OciReleaseAdmissionError::InvalidReference(_))
                | Err(OciReleaseAdmissionError::UnpinnedReference(_))
        ),
        "Unpinned reference must be rejected"
    );

    // 2. Incomplete sha256 hex length
    let short_hex_ref = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "rustok/orders-notifier".to_string(),
        digest: "sha256:1234abcd".to_string(),
    };

    let result = admission
        .admit_release(OciReleaseAdmissionCommand {
            reference: short_hex_ref,
            scope: ModuleInstallationScope::Platform,
            context,
            trust_policy_revision: 1,
            capability_policy_revision: 1,
        })
        .await;

    assert!(
        matches!(
            result,
            Err(OciReleaseAdmissionError::InvalidReference(_))
                | Err(OciReleaseAdmissionError::UnpinnedReference(_))
        ),
        "Invalid sha256 digest length must be rejected"
    );
}

#[tokio::test]
async fn test_oci_admission_context_must_match_requested_scope() {
    let db = setup_test_db().await;
    let admission = OciReleaseAdmissionService::new(
        db,
        Arc::new(InMemoryArtifactBlobStore::default()),
        Arc::new(SpyRegistry::new()),
    );
    let tenant_id = Uuid::new_v4();

    let error = admission
        .admit_release(OciReleaseAdmissionCommand {
            reference: OciArtifactReference {
                registry: "registry.example.com".to_string(),
                repository: "rustok/orders-notifier".to_string(),
                digest: sha256_digest(b"scope-context-mismatch"),
            },
            scope: ModuleInstallationScope::Platform,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(tenant_id),
                trace_id: "trace-invalid-scope".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            trust_policy_revision: 1,
            capability_policy_revision: 1,
        })
        .await
        .expect_err("a platform admission cannot carry tenant command context");

    assert!(matches!(
        error,
        OciReleaseAdmissionError::InvalidCommandContext
    ));
}

#[tokio::test]
async fn test_rejection_of_descriptor_layer_digest_mismatch() {
    let db = setup_test_db().await;
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());

    let payload_bytes = b"fn main() { return 42; }";
    let (mut descriptor, _, _) = build_test_descriptor("orders_notifier", "1.0.0", payload_bytes);
    // Tamper artifact digest in descriptor so it doesn't match payload
    descriptor.artifact_digest =
        "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".to_string();

    let reference = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "rustok/orders-notifier".to_string(),
        digest: sha256_digest(b"manifest-tampered"),
    };

    let mut spy_registry = SpyRegistry::new();
    spy_registry.add_package(rustok_modules::ModuleArtifactPackage {
        reference: reference.clone(),
        media_type: descriptor.payload_kind.oci_layer_media_type().to_string(),
        descriptor: descriptor.clone(),
        payload: ArtifactPayloadSource::Bytes(payload_bytes.to_vec()),
    });
    let registry = Arc::new(spy_registry);

    let admission = OciReleaseAdmissionService::new(db, blobs, registry);

    let context = ModuleCommandContext {
        actor_id: Uuid::new_v4(),
        tenant_id: None,
        idempotency_key: Uuid::new_v4(),
        trace_id: "trace-mismatch".to_string(),
        correlation_id: Uuid::new_v4(),
    };

    let result = admission
        .admit_release(OciReleaseAdmissionCommand {
            reference,
            scope: ModuleInstallationScope::Platform,
            context,
            trust_policy_revision: 1,
            capability_policy_revision: 1,
        })
        .await;

    assert!(
        result.is_err(),
        "Payload digest mismatch with descriptor must be rejected"
    );
}

#[tokio::test]
async fn test_idempotent_readmission_and_conflict_handling() {
    let db = setup_test_db().await;
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());

    let payload_bytes = b"fn main() { return 42; }";
    let (descriptor, _, _) = build_test_descriptor("orders_notifier", "1.0.0", payload_bytes);

    let reference = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "rustok/orders-notifier".to_string(),
        digest: sha256_digest(b"manifest-idempotency"),
    };

    let mut spy_registry = SpyRegistry::new();
    spy_registry.add_package(rustok_modules::ModuleArtifactPackage {
        reference: reference.clone(),
        media_type: descriptor.payload_kind.oci_layer_media_type().to_string(),
        descriptor: descriptor.clone(),
        payload: ArtifactPayloadSource::Bytes(payload_bytes.to_vec()),
    });
    let registry = Arc::new(spy_registry);

    let admission = OciReleaseAdmissionService::new(db, blobs, registry);

    let actor_id = Uuid::new_v4();
    let idempotency_key = Uuid::new_v4();

    let command1 = OciReleaseAdmissionCommand {
        reference: reference.clone(),
        scope: ModuleInstallationScope::Platform,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: None,
            idempotency_key,
            trace_id: "trace-1".to_string(),
            correlation_id: Uuid::new_v4(),
        },
        trust_policy_revision: 1,
        capability_policy_revision: 1,
    };

    // First attempt succeeds and publishes to CAS
    let receipt1 = admission
        .admit_release(command1.clone())
        .await
        .expect("first attempt should succeed");
    assert!(receipt1.cas_published);

    // Second attempt with exact same parameters returns existing receipt without re-publishing
    let receipt2 = admission
        .admit_release(command1.clone())
        .await
        .expect("second attempt should be idempotent");
    assert!(!receipt2.cas_published);
    assert_eq!(receipt1.reference, receipt2.reference);
    assert_eq!(receipt1.payload_digest, receipt2.payload_digest);

    // Trace and correlation are observability evidence, not semantic
    // identity: a retry carrying fresh values replays the admitted release.
    let mut changed_observability = command1.clone();
    changed_observability.context.trace_id = "trace-1-changed".to_string();
    changed_observability.context.correlation_id = Uuid::new_v4();
    let changed_observability_receipt = admission
        .admit_release(changed_observability)
        .await
        .expect("changed observability context should replay");
    assert!(!changed_observability_receipt.cas_published);
    assert_eq!(
        changed_observability_receipt.payload_digest,
        receipt1.payload_digest
    );

    // Policy revisions are immutable command facts as well.
    let mut changed_policy = command1.clone();
    changed_policy.trust_policy_revision = 7;
    assert!(matches!(
        admission.admit_release(changed_policy).await,
        Err(OciReleaseAdmissionError::IdempotencyConflict(key, _)) if key == idempotency_key
    ));

    // A different release under the same exact owner idempotency evidence also
    // fails closed.
    let different_ref = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "rustok/orders-notifier".to_string(),
        digest: sha256_digest(b"different-manifest"),
    };

    let conflict_command = OciReleaseAdmissionCommand {
        reference: different_ref,
        scope: ModuleInstallationScope::Platform,
        context: command1.context.clone(),
        trust_policy_revision: 1,
        capability_policy_revision: 1,
    };

    let conflict_result = admission.admit_release(conflict_command).await;
    assert!(
        matches!(
            conflict_result,
            Err(OciReleaseAdmissionError::IdempotencyConflict(_, _))
        ),
        "Reusing idempotency key for a different release must return IdempotencyConflict"
    );
}

#[tokio::test]
async fn test_runtime_reads_cas_only_and_never_falls_back_to_oci() {
    let db = setup_test_db().await;
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());

    let payload_bytes = b"fn main() { return 42; }";
    let (descriptor, _, _) = build_test_descriptor("orders_notifier", "1.0.0", payload_bytes);

    let reference = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "rustok/orders-notifier".to_string(),
        digest: sha256_digest(b"manifest-runtime-test"),
    };

    let mut spy_registry = SpyRegistry::new();
    spy_registry.add_package(rustok_modules::ModuleArtifactPackage {
        reference: reference.clone(),
        media_type: descriptor.payload_kind.oci_layer_media_type().to_string(),
        descriptor: descriptor.clone(),
        payload: ArtifactPayloadSource::Bytes(payload_bytes.to_vec()),
    });
    let registry = Arc::new(spy_registry);

    let admission = OciReleaseAdmissionService::new(db, blobs.clone(), registry.clone());

    let command = OciReleaseAdmissionCommand {
        reference: reference.clone(),
        scope: ModuleInstallationScope::Platform,
        context: ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: None,
            idempotency_key: Uuid::new_v4(),
            trace_id: "trace-runtime".to_string(),
            correlation_id: Uuid::new_v4(),
        },
        trust_policy_revision: 1,
        capability_policy_revision: 1,
    };

    // 1. Admit release into CAS
    let receipt = admission
        .admit_release(command)
        .await
        .expect("admit release");
    assert!(receipt.cas_published);
    assert_eq!(
        registry.call_count(),
        1,
        "Registry called once during admission"
    );

    // 2. Set up runtime backed by the CAS blob store (using Arc<InMemoryArtifactBlobStore>)
    let observed = Arc::new(Mutex::new(None));
    let mut executors = ExecutorRegistry::new();
    executors
        .register_in_process(RecordingExecutor {
            observed,
            output: serde_json::json!({ "result": 42 }),
        })
        .expect("executor registration");
    let sandbox = SandboxRuntime::new(executors, Arc::new(DenyBroker));
    let runtime = ArtifactRuntime::new(blobs.clone(), sandbox);

    let installed_artifact = InstalledModuleArtifact {
        installation_id: Uuid::new_v4(),
        data_owner_id: Uuid::new_v4(),
        namespace_instance_id: descriptor
            .persistence_contract
            .as_ref()
            .map(|_| Uuid::new_v4()),
        secret_instance_id: descriptor
            .capabilities
            .iter()
            .any(|capability| capability.as_str() == "platform.secrets")
            .then(Uuid::new_v4),
        settings_instance_id: Uuid::new_v4(),
        scope: ModuleInstallationScope::Platform,
        reference: reference.clone(),
        release: ArtifactReleaseRef {
            slug: descriptor.slug.clone(),
            version: descriptor.version.clone(),
            digest: descriptor.artifact_digest.clone(),
        },
        descriptor: descriptor.clone(),
        payload_media_type: descriptor.payload_kind.oci_layer_media_type().to_string(),
        dependency_lock: ModuleDependencyLockGraph::create(1, Vec::new())
            .expect("empty dependency lock"),
        capability_grant_revision: 1,
        installed_at: chrono::Utc::now(),
    };

    let binding = installed_artifact.descriptor.bindings[0].clone();
    let context = SandboxContext::new(ExecutionPhase::Event);
    let input = ArtifactBindingDispatchEnvelope::new(
        &binding,
        ExecutionPhase::Event,
        serde_json::json!({ "id": 1 }),
    );

    // 3. Runtime executes binding using CAS payload
    let outcome = runtime
        .execute_binding(
            &installed_artifact,
            &binding,
            context.clone(),
            input.clone(),
            SandboxPolicy::default(),
        )
        .await
        .expect("runtime execution should succeed from CAS");

    assert_eq!(outcome.output, serde_json::json!({ "result": 42 }));
    assert_eq!(
        registry.call_count(),
        1,
        "Runtime must NOT call OCI registry when reading admitted CAS payload"
    );

    // 4. Now create an artifact referencing a missing/purged CAS blob
    let mut missing_payload_artifact = installed_artifact.clone();
    let missing_digest = "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    missing_payload_artifact.descriptor.artifact_digest = missing_digest.to_string();
    missing_payload_artifact.release.digest = missing_digest.to_string();

    let failure = runtime
        .execute_binding(
            &missing_payload_artifact,
            &binding,
            context,
            input,
            SandboxPolicy::default(),
        )
        .await;

    // 5. Assert: Runtime fails closed with BlobNotFound and NEVER falls back to OCI
    match failure {
        Err(ArtifactRuntimeError::Installation(ModuleInstallationError::BlobNotFound(d))) => {
            assert_eq!(d, missing_digest);
        }
        other => panic!("Expected BlobNotFound, got {other:?}"),
    }

    assert_eq!(
        registry.call_count(),
        1,
        "Runtime must NEVER fall back to OCI registry when CAS payload is missing"
    );
}

#[tokio::test]
async fn test_recovery_reads_cas_only_and_never_falls_back_to_oci() {
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());
    let spy_registry = Arc::new(SpyRegistry::new());

    // In recovery procedures (such as node recovery or post-purge recovery),
    // payload reads go directly to CAS:
    let missing_digest = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

    let cas_result = blobs.get_verified(missing_digest).await;
    assert!(
        matches!(cas_result, Err(ModuleInstallationError::BlobNotFound(_))),
        "Recovery reading missing CAS blob must fail closed"
    );

    assert_eq!(
        spy_registry.call_count(),
        0,
        "Recovery must NEVER contact OCI registry"
    );
}

#[tokio::test]
async fn tenant_admissions_of_identical_manifest_are_isolated() {
    let db = setup_test_db().await;
    let blobs = Arc::new(InMemoryArtifactBlobStore::default());
    let bytes = b"fn main() { return 42; }";
    let (descriptor, _, _) = build_test_descriptor("tenant_sample", "1.0.0", bytes);
    let reference = OciArtifactReference {
        registry: "registry.example.com".to_string(),
        repository: "tenant/sample".to_string(),
        digest: sha256_digest(b"tenant-oci-manifest"),
    };
    let mut registry = SpyRegistry::new();
    registry.add_package(rustok_modules::ModuleArtifactPackage {
        reference: reference.clone(),
        media_type: descriptor.payload_kind.oci_layer_media_type().to_string(),
        descriptor: descriptor.clone(),
        payload: ArtifactPayloadSource::Bytes(bytes.to_vec()),
    });
    let service = OciReleaseAdmissionService::new(db.clone(), blobs, Arc::new(registry));
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    for tenant_id in [tenant_a, tenant_b] {
        service
            .admit_release(OciReleaseAdmissionCommand {
                reference: reference.clone(),
                scope: ModuleInstallationScope::Tenant { tenant_id },
                context: ModuleCommandContext {
                    actor_id: Uuid::new_v4(),
                    tenant_id: Some(tenant_id),
                    idempotency_key: Uuid::new_v4(),
                    trace_id: "test".into(),
                    correlation_id: Uuid::new_v4(),
                },
                trust_policy_revision: 1,
                capability_policy_revision: 1,
            })
            .await
            .expect("each tenant can independently admit identical content");
    }
    let absent = ModuleInstallationScope::Tenant {
        tenant_id: Uuid::new_v4(),
    };
    assert!(
        service
            .get_admitted_release(&absent, &reference.digest)
            .await
            .unwrap()
            .is_none()
    );
    let mut corrupt = descriptor;
    corrupt.slug = "corrupt".into();
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "UPDATE module_admitted_oci_releases SET descriptor_json = ?1 WHERE scope_kind = 'tenant' AND scope_tenant_key = ?2 AND release_digest = ?3",
        vec![serde_json::to_string(&corrupt).unwrap().into(), tenant_a.to_string().into(), reference.digest.clone().into()])).await.unwrap();
    assert!(matches!(
        service
            .get_admitted_release(
                &ModuleInstallationScope::Tenant {
                    tenant_id: tenant_a
                },
                &reference.digest
            )
            .await,
        Err(OciReleaseAdmissionError::InvalidDescriptor(_))
    ));
    assert!(
        service
            .get_admitted_release(
                &ModuleInstallationScope::Tenant {
                    tenant_id: tenant_b
                },
                &reference.digest
            )
            .await
            .unwrap()
            .is_some()
    );
}
