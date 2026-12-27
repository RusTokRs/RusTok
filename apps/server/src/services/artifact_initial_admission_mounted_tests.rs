//! Opt-in signed private-registry admission rehearsal.
//! The fixture driver starts actual HTTPS Distribution, the independent
//! pull and Cosign verifier workers, a disposable PostgreSQL server, and
//! ephemeral signing keys. Publication read-side facts are seeded by the
//! Modules owner's test-only fixture; the server admission path, owner
//! migrations, local durable CAS, RBAC and transactional outbox are real.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rustok_core::events::EventTransport;
use rustok_modules::{
    ArtifactBlobStore, DurableArtifactBlobStore, ModuleArtifactDescriptor,
    admission_test_fixture::{PublishedAdmissionFixture, seed_published_projection},
};
use rustok_test_utils::{postgres_fixture::with_postgres_database, unique_postgres_database_name};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::MigratorTrait;
use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MountedArtifact {
    label: String,
    reference: OciArtifactReference,
    descriptor: ModuleArtifactDescriptor,
    media_type: String,
    payload_file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MountedFixture {
    pull_endpoint: String,
    verification_endpoint: String,
    artifacts: Vec<MountedArtifact>,
}

fn fixture_tls(root: &Path, identity: &str) -> MutualTlsClientConfig {
    MutualTlsClientConfig::new(
        std::fs::read(root.join(format!("{identity}.pem"))).unwrap(),
        std::fs::read(root.join(format!("{identity}.key"))).unwrap(),
        std::fs::read(root.join("ca.pem")).unwrap(),
        "localhost",
    )
    .unwrap()
}

fn fixture_config(root: &Path, fixture: &MountedFixture) -> InitialAdmissionConfig {
    let host = &fixture.artifacts[0].reference.registry;
    assert!(
        fixture
            .artifacts
            .iter()
            .all(|artifact| artifact.reference.registry == *host)
    );
    let releases = fixture.artifacts.iter().map(|artifact| serde_json::json!({
        "tenant_id": null, "slug": artifact.descriptor.slug, "version": artifact.descriptor.version,
        "manifest_digest": artifact.reference.digest, "payload_digest": artifact.descriptor.artifact_digest,
        "capability_grant_revision": 7, "grants": [], "allow_platform_serving": false,
        "limits": {"wall_clock_ms":100,"instruction_budget":50000,"max_memory_bytes":67108864,"max_output_bytes":1048576,"max_concurrency":1}
    })).collect::<Vec<_>>();
    let policy = serde_json::json!({
        "trust_policy_revision": 3, "capability_policy_revision": 5,
        "registries": [{"registry_id":"official","host":host,"access":"private"}],
        "releases": releases
    });
    let policy = Arc::new(InitialAdmissionPolicy::parse(&policy.to_string()).unwrap());
    assert!(policy.requires_private_registry());
    InitialAdmissionConfig {
        endpoint: fixture.verification_endpoint.clone(),
        tls: fixture_tls(root, "verify-client"),
        private_registry: Some(PrivateRegistryConfig {
            endpoint: fixture.pull_endpoint.clone(),
            tls: fixture_tls(root, "allowed"),
        }),
        policy,
        admission_slots: Arc::new(tokio::sync::Semaphore::new(2)),
    }
}

fn runtime(
    db: DatabaseConnection,
    storage: Option<rustok_storage::StorageRuntime>,
    config: Option<InitialAdmissionConfig>,
) -> ServerRuntimeContext {
    let ctx = ServerRuntimeContext::new(
        db.clone(),
        crate::common::settings::RustokSettings::default(),
    );
    // The same durable outbox transport writes to the caller's owner
    // transaction. No memory event or fake permission registrar is installed.
    ctx.shared_insert::<Arc<dyn EventTransport>>(Arc::new(rustok_outbox::OutboxTransport::new(db)));
    if let Some(storage) = storage {
        ctx.shared_insert(storage);
    }
    ctx.shared_insert(RuntimeInitialAdmissionConfig(config.map(Arc::new)));
    ctx
}

async fn confirmation(
    ctx: &ServerRuntimeContext,
    authority: HostAuthorityContext,
    artifact: &MountedArtifact,
) -> ArtifactAdmissionConfirmation {
    let view = preview_platform(
        ctx,
        authority,
        &artifact.descriptor.slug,
        &artifact.descriptor.version,
    )
    .await
    .expect("published exact fixture must preview");
    assert_eq!(view.manifest_digest, artifact.reference.digest);
    assert_eq!(view.payload_digest, artifact.descriptor.artifact_digest);
    ArtifactAdmissionConfirmation {
        slug: view.slug,
        version: view.version,
        confirmation_digest: view.confirmation_digest,
        idempotency_key: Uuid::new_v4(),
    }
}

async fn assert_durable_counts(db: &DatabaseConnection, count: i64) {
    let row = db.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT (SELECT COUNT(*) FROM module_artifact_installations) AS installations,
        (SELECT COUNT(*) FROM module_artifact_installations WHERE scope_kind = 'platform' AND tenant_id IS NULL) AS platform_installations,
        (SELECT COUNT(*) FROM module_artifact_admissions) AS admissions,
        (SELECT COUNT(*) FROM module_artifact_admission_commands) AS receipts,
        (SELECT COUNT(*) FROM sys_events WHERE event_type = 'module.artifact.admitted' AND tenant_id IS NULL) AS events,
        (SELECT COUNT(*) FROM module_artifact_admissions WHERE status = 'active') AS active,
        (SELECT COUNT(*) FROM rbac_artifact_permission_installations) AS rbac_projections,
        (SELECT COUNT(*) FROM rbac_artifact_release_permission_admissions) AS rbac_releases"
    )).await.unwrap().unwrap();
    for field in [
        "installations",
        "platform_installations",
        "admissions",
        "receipts",
        "events",
        "rbac_projections",
        "rbac_releases",
    ] {
        assert_eq!(row.try_get::<i64>("", field).unwrap(), count, "{field}");
    }
    assert_eq!(row.try_get::<i64>("", "active").unwrap(), 0);
}

fn pull_calls(root: &Path) -> usize {
    match std::fs::read_to_string(root.join("pull.calls")) {
        Ok(calls) => calls.lines().count(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => panic!("could not read fixture pull-broker calls: {error}"),
    }
}

async fn wait_for_worker_loss(root: &Path) {
    std::fs::write(root.join("stop-workers"), b"stop").unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while !root.join("workers-stopped").exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("fixture must settle both workers before replay");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires scripts/verify/run-signed-private-admission-fixture.py and disposable PostgreSQL"]
async fn mounted_signed_private_admission_verifies_real_cosign_cas_and_replay() {
    let root =
        PathBuf::from(std::env::var_os("RUSTOK_SIGNED_ADMISSION_FIXTURE").expect("fixture root"));
    let admin_url = std::env::var("RUSTOK_SIGNED_ADMISSION_POSTGRES_URL")
        .expect("disposable PostgreSQL admin URL");
    let fixture: MountedFixture =
        serde_json::from_slice(&std::fs::read(root.join("fixture.json")).unwrap()).unwrap();
    let name = unique_postgres_database_name("signed_private_admission");
    with_postgres_database(&admin_url, &name, |database| async move {
        let durable = database.connection();
        rustok_migrations::Migrator::up(&durable, None).await.unwrap_or_else(|error| panic!("real migration inventory failed: {error}"));
        // The owner test fixture shadows the already-published catalog read
        // projections on exactly one session. The actual installation and
        // RBAC tables remain durable and observable from the second pool.
        let db = database.connect_single_session().await.unwrap();
        seed_published_projection(&db, "official", &fixture.artifacts.iter().map(|artifact| PublishedAdmissionFixture {
            reference: artifact.reference.clone(), descriptor: artifact.descriptor.clone(), media_type: artifact.media_type.clone()
        }).collect::<Vec<_>>()).await.unwrap();
        let owner = ModuleControlPlane::new(durable.clone());
        owner.composition().ensure_active_snapshot(&serde_json::json!({"modules": {"native_reserved": {}}}), "signed-fixture").await.unwrap();
        let mut storage_config = rustok_storage::StorageConfig::default();
        storage_config.bind_local_base_dir(root.join("cas"));
        storage_config.local.fsync = true;
        let storage = rustok_storage::StorageRuntime::from_config(&storage_config).await.unwrap();
        let ctx = runtime(db, Some(storage.clone()), Some(fixture_config(&root, &fixture)));
        let authority = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
        let read = HostAuthorityContext::read(authority.actor_id()).unwrap();

        // A host read credential cannot even preview platform admission.
        let good = fixture.artifacts.iter().find(|case| case.label == "valid").unwrap();
        rustok_api::with_host_authority_scope(Some(read), async {
            assert!(preview_platform(&ctx, read, &good.descriptor.slug, &good.descriptor.version).await.is_err());
        }).await;

        let (committed, original, fresh) = rustok_api::with_host_authority_scope(Some(authority), async {
            assert_durable_counts(&durable, 0).await;
            for label in ["unsigned", "wrong_key", "bad_provenance", "bad_sbom", "unapproved_repository"] {
                let item = fixture.artifacts.iter().find(|case| case.label == label).unwrap();
                let input = confirmation(&ctx, authority, item).await;
                let before = pull_calls(&root);
                let denied = confirm_platform(&ctx, authority, input).await;
                assert!(denied.is_err(), "{label}: independently invalid signed admission must fail");
                assert_eq!(pull_calls(&root), before + 1, "{label}: admission reached the private registry worker");
                assert_durable_counts(&durable, 0).await;
                assert!(owner.artifact_blob_store(storage.clone()).published_digests().await.unwrap().is_empty(),
                    "{label}: rejected artifact must not publish a CAS object");
            }

            let input = confirmation(&ctx, authority, good).await;
            let before = pull_calls(&root);
            let mut stale = input.clone();
            stale.confirmation_digest = format!("sha256:{}", "0".repeat(64));
            assert!(confirm_platform(&ctx, authority, stale).await.is_err());
            assert_eq!(pull_calls(&root), before, "stale review must not begin OCI access");
            assert_durable_counts(&durable, 0).await;

            let committed = confirm_platform(&ctx, authority, input.clone()).await.unwrap_or_else(|error| panic!("actual signed private admission failed: {error:?}"));
            assert!(committed.created);
            assert_eq!(pull_calls(&root), before + 1);
            assert_eq!(committed.permission_registration, "registered");
            assert_durable_counts(&durable, 1).await;
            let bytes = owner.artifact_blob_store(storage.clone()).get_verified(&good.descriptor.artifact_digest).await.unwrap();
            assert_eq!(bytes, std::fs::read(root.join(&good.payload_file)).unwrap());
            let stored = durable.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres, "SELECT CAST(verification_evidence AS TEXT) AS evidence FROM module_artifact_admissions WHERE installation_id=$1",
                vec![committed.installation_id.into()],
            )).await.unwrap().unwrap();
            let evidence: ArtifactVerificationEvidence = serde_json::from_str(&stored.try_get::<String>("","evidence").unwrap()).unwrap();
            assert_eq!(evidence.signer_identity, "fixture-first-party");
            assert_eq!(evidence.manifest_digest, good.reference.digest);
            assert_eq!(evidence.payload_digest, good.descriptor.artifact_digest);
            assert_eq!(evidence.media_type, good.media_type);
            assert_eq!(evidence.trust_policy_revision, 3);
            assert_eq!(evidence.capability_policy_revision, 5);
            assert!(evidence.signature_verified && evidence.provenance_verified && evidence.sbom_verified && evidence.license_policy_verified && evidence.vulnerability_policy_verified);
            assert_eq!(evidence.evidence.len(), 3);
            let fresh = confirmation(&ctx, authority, fixture.artifacts.iter().find(|case| case.label == "fresh_after_loss").unwrap()).await;
            (committed, input, fresh)
        }).await;

        let completed_pulls = pull_calls(&root);
        wait_for_worker_loss(&root).await;
        // Fresh admission still has a reviewed policy and exact catalog
        // preview, but both external workers are now physically gone.
        rustok_api::with_host_authority_scope(Some(authority), async {
            assert!(confirm_platform(&ctx, authority, fresh).await.is_err());
            assert_durable_counts(&durable, 1).await;
        }).await;

        // Replay through another durable connection and an application host
        // with admission disabled, no mounted catalog fixture or storage.
        let recovery = runtime(database.connect().await.unwrap(), None, None);
        rustok_api::with_host_authority_scope(Some(authority), async {
            let replay = confirm_platform(&recovery, authority, original.clone()).await.unwrap();
            assert_eq!(replay.installation_id, committed.installation_id);
            assert!(!replay.created);
            assert_eq!(replay.permission_registration, "registered");
        }).await;
        let foreign = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
        rustok_api::with_host_authority_scope(Some(foreign), async {
            assert!(confirm_platform(&recovery, foreign, original).await.is_err());
        }).await;
        assert_durable_counts(&durable, 1).await;
        assert_eq!(pull_calls(&root), completed_pulls, "worker loss and replay cannot start a pull");
        assert_eq!(owner.artifact_blob_store(storage).published_digests().await.unwrap().len(), 1);
        Ok::<(), sea_orm::DbErr>(())
    }).await.unwrap();
}

// This mounted consumer uses the actual owner-published WASM catalog from the
// KMS publication fixture (not the temporary projection above). The HTTP
// router, tenant resolution, bearer admission, request RBAC scope, merged
// GraphQL root, module security extensions and governed runtime are real.
// Only test users/credentials, host policy and locale are fixture facts.
async fn published_ingress_user(
    db: &DatabaseConnection,
    config: &crate::auth::AuthConfig,
    tenant: Uuid,
    role: rustok_core::UserRole,
) -> (String, Uuid) {
    use crate::models::{sessions, users};
    use sea_orm::{ActiveModelTrait, Set, TransactionTrait};

    let mut user = users::ActiveModel::new(
        tenant,
        &format!("{}@example.invalid", Uuid::new_v4()),
        "fixture-password-hash",
    );
    user.status = Set(rustok_core::UserStatus::Active);
    user.email_verified_at = Set(Some(chrono::Utc::now().into()));
    let user = user.insert(db).await.unwrap();
    let tx = db.begin().await.unwrap();
    rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(&tx, tenant, user.id, role.clone())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let session = sessions::ActiveModel::new(
        tenant,
        user.id,
        Uuid::new_v4().to_string(),
        chrono::Utc::now() + chrono::Duration::hours(1),
        None,
        None,
    )
    .insert(db)
    .await
    .unwrap();
    (
        crate::auth::encode_access_token(config, user.id, tenant, role, session.id).unwrap(),
        session.id,
    )
}

async fn ingress_post(
    app: &axum::Router,
    path: &str,
    tenant: Uuid,
    token: Option<&str>,
    body: serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, header},
    };
    use tower::ServiceExt;
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("X-Tenant-ID", tenant.to_string())
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())
    });
    (status, body)
}

async fn ingress_graphql(
    app: &axum::Router,
    tenant: Uuid,
    token: &str,
    query: &str,
) -> serde_json::Value {
    let (status, body) = ingress_post(
        app,
        crate::controllers::graphql::GRAPHQL_HTTP_PATH,
        tenant,
        Some(token),
        serde_json::json!({"query":query}),
    )
    .await;
    assert!(status.is_success(), "GraphQL HTTP status {status}: {body}");
    body
}

fn graphql_data(body: &serde_json::Value) -> &serde_json::Value {
    assert!(
        body.get("errors").is_none(),
        "GraphQL operation failed: {body}"
    );
    &body["data"]
}

async fn ingress_serving(app: &axum::Router, tenant: Uuid, token: &str, expected: Uuid) {
    let response = ingress_graphql(
        app,
        tenant,
        token,
        "{ tenantArtifactInstallations { installationId status scopeKind version revision } }",
    )
    .await;
    let inventory = graphql_data(&response)["tenantArtifactInstallations"]
        .as_array()
        .unwrap();
    let active: Vec<_> = inventory
        .iter()
        .filter(|row| row["status"] == "active")
        .collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["installationId"], expected.to_string());
    assert_eq!(active[0]["scopeKind"], "tenant");
}

// The external worker is explicitly reviewed by the fixture operator. The
// production client validates mTLS, protocol and canonical identity; this
// separate test preflight additionally pins the exact supplied deployment.
async fn reviewed_alloy_worker_identity() -> rustok_sandbox_transport::SandboxWorkerIdentity {
    let endpoint = tonic::transport::Endpoint::from_shared(
        std::env::var("RUSTOK_SANDBOX_WORKER_ENDPOINT").unwrap(),
    )
    .unwrap();
    let tls = MutualTlsClientConfig::from_env_prefix("RUSTOK_SANDBOX").unwrap();
    let worker = tokio::time::timeout(Duration::from_secs(10), async {
        let executor = rustok_sandbox_transport::GrpcRhaiExecutor::connect_with_tls(
            endpoint,
            tls.tls_config(),
        )
        .await?;
        executor.worker_identity().await
    })
    .await
    .expect("external Rhai worker preflight timed out")
    .expect("external Rhai worker must supply verified mTLS identity");
    assert_eq!(
        worker.worker_image_digest,
        std::env::var("RUSTOK_OWNER_SERVER_SANDBOX_IMAGE_DIGEST").unwrap()
    );
    assert_eq!(
        worker.isolation_runtime,
        std::env::var("RUSTOK_OWNER_SERVER_SANDBOX_RUNTIME").unwrap()
    );
    assert_eq!(
        worker.executor_binary_digest,
        std::env::var("RUSTOK_OWNER_SERVER_SANDBOX_BINARY_DIGEST").unwrap()
    );
    assert_eq!(worker.engine_build_digest, worker.executor_binary_digest);
    assert_eq!(
        worker.engine_config_digest,
        std::env::var("RUSTOK_OWNER_SERVER_SANDBOX_ATTESTATION_DIGEST").unwrap()
    );
    worker
}

#[tokio::test]
#[ignore = "requires the explicit externally deployed hardened Rhai worker and fixture TLS/identity pins"]
async fn published_alloy_worker_preflight() {
    let _verified = reviewed_alloy_worker_identity().await;
}

async fn control_alloy_transport(command: &str) {
    let request =
        PathBuf::from(std::env::var_os("RUSTOK_OWNER_SERVER_SANDBOX_FAULT_CONTROL").unwrap());
    let temporary = request.with_extension("tmp");
    std::fs::write(&temporary, command).unwrap();
    std::fs::rename(temporary, &request).unwrap();
    let ack = request.with_extension("ack");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match std::fs::read_to_string(&ack) {
                Ok(value) if value == command => break,
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("cannot read fixture relay acknowledgment: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("fixture relay must acknowledge transport change");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real two-version owner publication via run-kms-publication-fixture.py --server-test-binary"]
async fn published_artifacts_through_authenticated_http_and_graphql() {
    use crate::{
        auth::test_auth_config,
        graphql::{
            module_security::GraphqlModuleSecurityPolicy,
            principal_tenant_security::GraphqlPrincipalTenantPolicy,
            schema::{Mutation, Query, Subscription},
            security::GraphqlSecurityPolicy,
            tenant_security::GraphqlTenantPolicy,
        },
        models::{sessions, tenants},
        services::{
            auth_admin_mutation_provider::ServerAuthAdminMutationProvider,
            cache_runtime::ensure_cache_service, server_runtime_context::ServerAuthRuntime,
        },
    };
    use axum::{Extension, http::StatusCode, middleware};
    use rustok_api::request::ResolvedRequestLocale;
    use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions, UserRole};
    use sea_orm::{ActiveModelTrait, Database, Set};
    use serde_json::json;

    const PREVIEW: &str = "/api/modules/artifact-admission/preview";
    const CONFIRM: &str = "/api/modules/artifact-admission";

    let root = PathBuf::from(std::env::var_os("RUSTOK_KMS_PUBLICATION_FIXTURE").unwrap());
    let db = Database::connect(std::env::var("RUSTOK_OWNER_SERVER_POSTGRES_URL").unwrap())
        .await
        .unwrap();
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    assert_durable_counts(&db, 0).await;
    let owner = ModuleControlPlane::new(db.clone());
    let mut catalog = owner
        .publication()
        .published_artifact_contracts()
        .await
        .unwrap();
    catalog.sort_by(|a, b| a.descriptor.version.cmp(&b.descriptor.version));
    assert_eq!(catalog.len(), 2);
    assert_eq!(catalog[0].descriptor.version, "1.0.0");
    assert_eq!(catalog[1].descriptor.version, "2.0.0");
    assert_eq!(catalog[0].descriptor.slug, catalog[1].descriptor.slug);
    let references: Vec<OciArtifactReference> =
        serde_json::from_slice(&std::fs::read(root.join("owner-published.json")).unwrap()).unwrap();
    use rustok_modules::{ArtifactPayloadKind, ModuleRuntimeBindingKind};
    let payload_kind = match std::env::var("RUSTOK_OWNER_SERVER_PAYLOAD_KIND")
        .unwrap()
        .as_str()
    {
        "rhai" => ArtifactPayloadKind::Rhai,
        "wasm_component" => ArtifactPayloadKind::WasmComponent,
        other => panic!("unknown mounted publication payload kind: {other}"),
    };
    let is_alloy = payload_kind == ArtifactPayloadKind::Rhai;
    let reference_stride = if is_alloy { 1 } else { 2 };
    assert_eq!(references.len(), catalog.len() * reference_stride);
    for (release, reference) in catalog
        .iter()
        .zip(references.iter().step_by(reference_stride))
    {
        assert_eq!(release.artifact.oci_manifest_digest, reference.digest);
        assert_eq!(release.artifact.repository, reference.repository);
        assert_eq!(release.descriptor.payload_kind, payload_kind);
        assert_eq!(
            release.artifact.registry_id,
            catalog[0].artifact.registry_id
        );
        assert_eq!(reference.registry, references[0].registry);
    }
    let reviewed_worker = if is_alloy {
        Some(reviewed_alloy_worker_identity().await)
    } else {
        assert!(std::env::var_os("RUSTOK_SANDBOX_WORKER_ENDPOINT").is_none());
        None
    };
    let tenant =
        tenants::ActiveModel::new("Ingress tenant", &format!("ingress-{}", Uuid::new_v4()))
            .insert(&db)
            .await
            .unwrap();
    let other = tenants::ActiveModel::new("Other tenant", &format!("other-{}", Uuid::new_v4()))
        .insert(&db)
        .await
        .unwrap();
    let config = test_auth_config("mounted-ingress-test-key-not-a-production-secret".into());
    let (operator, _) = published_ingress_user(&db, &config, tenant.id, UserRole::SuperAdmin).await;
    let (foreign, _) = published_ingress_user(&db, &config, tenant.id, UserRole::SuperAdmin).await;
    let (reader, _) = published_ingress_user(&db, &config, tenant.id, UserRole::Customer).await;
    let (other_operator, _) =
        published_ingress_user(&db, &config, other.id, UserRole::SuperAdmin).await;
    let (revoked, revoked_session) =
        published_ingress_user(&db, &config, tenant.id, UserRole::SuperAdmin).await;

    let release_policies = catalog.iter().zip(references.iter().step_by(reference_stride)).map(|(release, reference)| json!({
        "tenant_id":tenant.id, "slug":release.descriptor.slug, "version":release.descriptor.version,
        "manifest_digest":reference.digest, "payload_digest":release.descriptor.artifact_digest,
        "capability_grant_revision":7, "grants":[], "limits":SandboxLimits::default(),
    })).collect::<Vec<_>>();
    let admission_config = |policies: Vec<serde_json::Value>| {
        InitialAdmissionConfig {
        endpoint: std::env::var("RUSTOK_OWNER_SERVER_VERIFY_ENDPOINT").unwrap(),
        tls: fixture_tls(&root, "allowed"),
        private_registry: Some(PrivateRegistryConfig {
            endpoint: std::env::var("RUSTOK_OWNER_SERVER_PULL_ENDPOINT").unwrap(),
            tls: fixture_tls(&root, "denied"),
        }),
        policy: Arc::new(InitialAdmissionPolicy::parse(&json!({
            "trust_policy_revision":3, "capability_policy_revision":5,
            "registries":[{"registry_id":catalog[0].artifact.registry_id,"host":references[0].registry,"access":"private"}],
            "releases":policies
        }).to_string()).unwrap()),
        admission_slots: Arc::new(tokio::sync::Semaphore::new(2)),
    }
    };
    let mut storage_config = rustok_storage::StorageConfig::default();
    storage_config.bind_local_base_dir(root.join("server-cas"));
    storage_config.local.fsync = true;
    let storage = rustok_storage::StorageRuntime::from_config(&storage_config)
        .await
        .unwrap();
    let ctx = runtime(
        db.clone(),
        Some(storage.clone()),
        Some(admission_config(release_policies.clone())),
    );
    let cache = ensure_cache_service(&ctx);
    crate::middleware::tenant::init_tenant_cache_infrastructure(&ctx, &cache)
        .await
        .unwrap();
    let registry: ModuleRegistry = crate::modules::build_registry();
    let composition =
        crate::services::platform_composition::PlatformCompositionService::active_snapshot(&db)
            .await
            .unwrap();
    assert!(
        composition
            .manifest
            .modules
            .values()
            .all(|module| module.required)
    );
    assert_eq!(composition.manifest.modules.len(), registry.list().len());
    ctx.shared_insert(registry.clone());
    let mut extensions = ModuleRuntimeExtensions::default();
    extensions.insert(Arc::new(ServerAuthAdminMutationProvider::attached(
        &ctx,
        config.clone(),
    )));
    ctx.shared_insert(Arc::new(extensions));
    let schema = Arc::new(
        async_graphql::Schema::build(
            Query::default(),
            Mutation::default(),
            Subscription::default(),
        )
        .limit_depth(12)
        .limit_complexity(600)
        .extension(GraphqlPrincipalTenantPolicy)
        .extension(GraphqlTenantPolicy)
        .extension(GraphqlSecurityPolicy)
        .extension(GraphqlModuleSecurityPolicy)
        .data(crate::services::event_bus::transactional_event_bus_from_context(&ctx))
        .finish(),
    );
    let auth_runtime = ServerAuthRuntime::new(ctx.clone(), config);
    let app = crate::controllers::artifact_initial_admission::router()
        .merge(crate::controllers::graphql::router())
        .layer(Extension(registry))
        .layer(Extension(schema))
        .layer(Extension(ResolvedRequestLocale {
            requested_locale: None,
            effective_locale: "en".into(),
        }))
        .layer(middleware::from_fn_with_state(
            auth_runtime.clone(),
            crate::middleware::auth_context::resolve_optional,
        ))
        .layer(middleware::from_fn_with_state(
            ctx.clone(),
            crate::middleware::tenant::resolve,
        ))
        .with_state(auth_runtime);

    let before_pulls = pull_calls(&root);
    let selection = json!({"slug":catalog[0].descriptor.slug,"version":"1.0.0"});
    for (selected_tenant, token) in [
        (tenant.id, None),
        (tenant.id, Some(reader.as_str())),
        (other.id, Some(operator.as_str())),
        (other.id, Some(other_operator.as_str())),
    ] {
        let (status, body) =
            ingress_post(&app, PREVIEW, selected_tenant, token, selection.clone()).await;
        assert!(
            status.is_client_error(),
            "unauthorized or unapproved tenant preview must fail: {status}: {body}"
        );
    }
    assert_eq!(pull_calls(&root), before_pulls);

    let mut installed: Vec<Uuid> = Vec::new();
    let mut activated = Vec::new();
    for release in &catalog {
        let (status, preview) = ingress_post(
            &app,
            PREVIEW,
            tenant.id,
            Some(&operator),
            json!({"slug":release.descriptor.slug,"version":release.descriptor.version}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        let view: ArtifactAdmissionPreviewView = serde_json::from_value(preview).unwrap();
        assert_eq!(view.manifest_digest, release.artifact.oci_manifest_digest);
        assert_eq!(view.payload_digest, release.descriptor.artifact_digest);
        let input = ArtifactAdmissionConfirmation {
            slug: view.slug,
            version: view.version,
            confirmation_digest: view.confirmation_digest,
            idempotency_key: Uuid::new_v4(),
        };
        let mut stale = input.clone();
        stale.confirmation_digest = format!("sha256:{}", "0".repeat(64));
        let (status, body) = ingress_post(
            &app,
            CONFIRM,
            tenant.id,
            Some(&operator),
            serde_json::to_value(&stale).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(pull_calls(&root), before_pulls + installed.len());

        let payload = serde_json::to_value(&input).unwrap();
        let (status, admitted) =
            ingress_post(&app, CONFIRM, tenant.id, Some(&operator), payload.clone()).await;
        assert_eq!(status, StatusCode::OK, "{admitted}");
        let receipt: ArtifactAdmissionReceiptView = serde_json::from_value(admitted).unwrap();
        assert!(receipt.created);
        assert_eq!(receipt.permission_registration, "registered");
        assert_eq!(pull_calls(&root), before_pulls + installed.len() + 1);
        assert_eq!(
            rustok_modules::canonical_artifact_descriptor_digest(&release.descriptor),
            release.artifact.descriptor_digest
        );
        assert!(
            !owner
                .artifact_blob_store(storage.clone())
                .get_verified(&release.descriptor.artifact_digest)
                .await
                .unwrap()
                .is_empty()
        );

        // Durable receipts are partitioned by scope and actor. A second
        // authorized manager may initiate a new admission with their own
        // command identity, but cannot recover this actor's receipt when
        // the registry/admission configuration is gone.
        ctx.shared_insert(RuntimeInitialAdmissionConfig(None));
        let (status, replay) =
            ingress_post(&app, CONFIRM, tenant.id, Some(&operator), payload.clone()).await;
        assert_eq!(status, StatusCode::OK, "{replay}");
        let replay: ArtifactAdmissionReceiptView = serde_json::from_value(replay).unwrap();
        assert_eq!(replay.installation_id, receipt.installation_id);
        assert!(!replay.created);
        let (status, denied) =
            ingress_post(&app, CONFIRM, tenant.id, Some(&foreign), payload.clone()).await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "foreign actor cannot recover receipt: {denied}"
        );
        let (status, denied) =
            ingress_post(&app, CONFIRM, tenant.id, Some(&reader), payload.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
        ctx.shared_insert(RuntimeInitialAdmissionConfig(Some(Arc::new(
            admission_config(release_policies.clone()),
        ))));
        assert_eq!(pull_calls(&root), before_pulls + installed.len() + 1);
        if let Some(previous) = installed.last() {
            ingress_serving(&app, tenant.id, &operator, *previous).await;
        }
        let inventory = ingress_graphql(
            &app,
            tenant.id,
            &operator,
            "{ tenantArtifactInstallations { installationId status scopeKind version revision } }",
        )
        .await;
        let rows = graphql_data(&inventory)["tenantArtifactInstallations"]
            .as_array()
            .unwrap();
        assert!(rows.iter().any(
            |r| r["installationId"] == receipt.installation_id.to_string()
                && r["status"] == "admitted"
                && r["revision"] == "1"
        ));
        let mutation = format!(
            r#"mutation {{ startGovernedTenantArtifactTransition(installationId: "{}", expectedRevision: 1, observationSeconds: 120, reason: "mounted server upgrade", idempotencyKey: "{}") {{ operationId checkpointRevision installationId predecessorInstallationId readinessReceiptIds resumed }} }}"#,
            receipt.installation_id,
            Uuid::new_v4()
        );
        let denied = ingress_graphql(&app, tenant.id, &reader, &mutation).await;
        assert!(denied.get("errors").is_some(), "customer cannot activate");
        let denied = ingress_graphql(&app, other.id, &other_operator, &mutation).await;
        assert!(
            denied.get("errors").is_some(),
            "other tenant cannot activate"
        );
        // With the first release finalized, cut only this fixture's TLS
        // relay to the real Rhai worker. The cached governed pool must fail,
        // not run in process or stamp readiness for the successor. Resume
        // the same staged operation after restoring the remote transport.
        let interrupted = if is_alloy && !installed.is_empty() {
            control_alloy_transport("pause").await;
            let blocked = tokio::time::timeout(
                Duration::from_secs(20),
                ingress_graphql(&app, tenant.id, &operator, &mutation),
            )
            .await
            .expect("worker loss must fail within the governed request deadline");
            assert!(
                blocked.get("errors").is_some(),
                "lost worker must block activation: {blocked}"
            );
            ingress_serving(&app, tenant.id, &operator, installed[0]).await;
            let staged =
                rustok_modules::TransitionCheckpointStore::list_active_checkpoints_for_tenant(
                    &db,
                    Some(tenant.id),
                )
                .await
                .unwrap()
                .into_iter()
                .find(|checkpoint| {
                    checkpoint.candidate_digest == release.descriptor.artifact_digest
                })
                .expect("failed smoke must retain one resumable candidate checkpoint");
            assert_eq!(
                staged.state,
                rustok_modules::ModuleTransitionState::PreStaging
            );
            assert_eq!(
                staged.predecessor_digest.as_ref(),
                Some(&catalog[0].descriptor.artifact_digest)
            );
            let rows = db
                .query_all_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT id FROM module_executor_readiness_receipts WHERE operation_id=$1",
                    vec![staged.operation_id.into()],
                ))
                .await
                .unwrap();
            assert!(
                rows.is_empty(),
                "a lost worker cannot mint any readiness receipts"
            );
            assert_eq!(pull_calls(&root), before_pulls + installed.len() + 1);
            control_alloy_transport("resume").await;
            let cached_worker = crate::services::artifact_runtime::sandbox_rhai_executor(&ctx)
                .await
                .expect("the existing server worker client remains composed");
            let restored_identity = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if let Ok(Ok(identity)) = tokio::time::timeout(
                        Duration::from_secs(2),
                        cached_worker.worker_identity(),
                    )
                    .await
                    {
                        break identity;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .expect("the cached mTLS worker connection must recover");
            assert_eq!(Some(&restored_identity), reviewed_worker.as_ref());
            Some(staged.operation_id)
        } else {
            None
        };
        let response = ingress_graphql(&app, tenant.id, &operator, &mutation).await;
        let transition = graphql_data(&response)["startGovernedTenantArtifactTransition"].clone();
        // Read the production pool composed by the authenticated mutation,
        // then compare its durable receipts to the exact worker/catalog.
        let readiness = crate::services::artifact_runtime::governed_readiness(&ctx)
            .await
            .expect("compose real governed runtime pools");
        let placement = if is_alloy {
            rustok_sandbox::SandboxExecutorPlacement::IsolatedWorker
        } else {
            rustok_sandbox::SandboxExecutorPlacement::InProcess
        };
        assert_eq!(readiness.placement_policy.required_placement, placement);
        assert!(!readiness.placement_policy.allow_in_process_fallback);
        let pool = readiness
            .required_pools
            .iter()
            .find(|pool| pool.placement == placement)
            .expect("expected serving pool");
        assert_eq!(readiness.required_pools.len(), if is_alloy { 2 } else { 1 });
        if let Some(worker) = &reviewed_worker {
            assert_eq!(
                pool.fingerprint.executor_binary_digest,
                worker.executor_binary_digest
            );
            assert_eq!(
                pool.fingerprint.engine_build_digest,
                worker.engine_build_digest
            );
            assert_eq!(
                pool.fingerprint.engine_config_revision,
                worker.engine_config_digest
            );
            assert_eq!(
                pool.fingerprint.isolated_worker_image_digest.as_ref(),
                Some(&worker.worker_image_digest)
            );
            assert_eq!(
                pool.fingerprint.target_cpu_contract,
                worker.target_cpu_contract
            );
            assert_eq!(pool.fingerprint.runtime_abi, worker.runtime_abi);
            assert!(pool.placement_attestation.is_some());
        }
        assert_eq!(
            transition["installationId"],
            receipt.installation_id.to_string()
        );
        assert_eq!(
            transition["readinessReceiptIds"].as_array().unwrap().len(),
            installed.len() + 1
        );
        assert_eq!(
            transition["resumed"].as_bool().unwrap(),
            interrupted.is_some()
        );
        if let Some(operation) = interrupted {
            assert_eq!(transition["operationId"], operation.to_string());
        }
        let operation = Uuid::parse_str(transition["operationId"].as_str().unwrap()).unwrap();
        let receipts = db.query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id, installation_id, release_digest, payload_digest, runtime_fingerprint, pool_id, pool_generation, placement, placement_policy_revision, scope_kind, scope_tenant_key, capability_routes_verified, smoke_passed, smoke_binding_id, smoke_output_digest FROM module_executor_readiness_receipts WHERE operation_id=$1",
            vec![operation.into()],
        )).await.unwrap();
        assert_eq!(receipts.len(), installed.len() + 1);
        let expected_receipts = std::iter::once((receipt.installation_id, release))
            .chain(installed.iter().copied().zip(catalog.iter()));
        for (installation, exact_release) in expected_receipts {
            let row = receipts
                .iter()
                .find(|row| row.try_get::<Uuid>("", "installation_id").unwrap() == installation)
                .unwrap();
            assert!(
                transition["readinessReceiptIds"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(row.try_get::<Uuid>("", "id").unwrap().to_string()))
            );
            assert_eq!(
                row.try_get::<String>("", "release_digest").unwrap(),
                exact_release.artifact.oci_manifest_digest
            );
            assert_eq!(
                row.try_get::<String>("", "payload_digest").unwrap(),
                exact_release.descriptor.artifact_digest
            );
            assert_eq!(
                row.try_get::<String>("", "runtime_fingerprint").unwrap(),
                pool.fingerprint.compute_digest()
            );
            assert_eq!(row.try_get::<String>("", "pool_id").unwrap(), pool.pool_id);
            assert_eq!(
                row.try_get::<i64>("", "pool_generation").unwrap(),
                i64::try_from(pool.pool_generation).unwrap()
            );
            assert_eq!(
                row.try_get::<String>("", "placement").unwrap(),
                if is_alloy {
                    "isolated_worker"
                } else {
                    "in_process"
                }
            );
            assert_eq!(
                row.try_get::<i64>("", "placement_policy_revision").unwrap(),
                i64::try_from(readiness.placement_policy.policy_revision).unwrap()
            );
            assert_eq!(row.try_get::<String>("", "scope_kind").unwrap(), "tenant");
            assert_eq!(
                row.try_get::<String>("", "scope_tenant_key").unwrap(),
                tenant.id.to_string()
            );
            assert!(
                row.try_get::<bool>("", "capability_routes_verified")
                    .unwrap()
            );
            assert!(row.try_get::<bool>("", "smoke_passed").unwrap());
            let binding = exact_release
                .descriptor
                .bindings
                .iter()
                .find(|binding| binding.kind == ModuleRuntimeBindingKind::ActivationSmoke)
                .unwrap();
            assert_eq!(
                row.try_get::<String>("", "smoke_binding_id").unwrap(),
                binding.id
            );
            use sha2::{Digest, Sha256};
            let output =
                serde_json::to_vec(&json!({"version":exact_release.descriptor.version})).unwrap();
            assert_eq!(
                row.try_get::<String>("", "smoke_output_digest").unwrap(),
                format!("sha256:{}", hex::encode(Sha256::digest(output)))
            );
        }
        if let Some(previous) = installed.last() {
            assert_eq!(
                transition["predecessorInstallationId"],
                previous.to_string()
            );
        } else {
            assert!(transition["predecessorInstallationId"].is_null());
        }
        ingress_serving(&app, tenant.id, &operator, receipt.installation_id).await;
        let replay = ingress_graphql(&app, tenant.id, &operator, &mutation).await;
        let data = &graphql_data(&replay)["startGovernedTenantArtifactTransition"];
        assert_eq!(data["operationId"], transition["operationId"]);
        assert!(data["resumed"].as_bool().unwrap());

        if installed.is_empty() {
            let finalize = format!(
                r#"mutation {{ finalizeModuleTransition(operationId: "{}", expectedRevision: {}, idempotencyKey: "{}") {{ operationId }} }}"#,
                transition["operationId"].as_str().unwrap(),
                transition["checkpointRevision"],
                Uuid::new_v4()
            );
            let finalized = ingress_graphql(&app, tenant.id, &operator, &finalize).await;
            assert_eq!(
                graphql_data(&finalized)["finalizeModuleTransition"]["operationId"],
                transition["operationId"]
            );
        }
        installed.push(receipt.installation_id);
        activated.push(transition);
    }
    let successor = &activated[1];
    let rollback = format!(
        r#"mutation {{ rollbackModuleTransition(operationId: "{}", expectedRevision: {}, reason: "restore exact predecessor", idempotencyKey: "{}") {{ operationId sourceInstallationId targetInstallationId }} }}"#,
        successor["operationId"].as_str().unwrap(),
        successor["checkpointRevision"],
        Uuid::new_v4()
    );
    ctx.shared_insert(RuntimeInitialAdmissionConfig(Some(Arc::new(
        admission_config(vec![release_policies[1].clone()]),
    ))));
    let blocked = ingress_graphql(&app, tenant.id, &operator, &rollback).await;
    assert!(
        blocked.get("errors").is_some(),
        "withdrawn predecessor policy must block rollback"
    );
    ingress_serving(&app, tenant.id, &operator, installed[1]).await;
    ctx.shared_insert(RuntimeInitialAdmissionConfig(Some(Arc::new(
        admission_config(release_policies),
    ))));
    sessions::ActiveModel {
        id: Set(revoked_session),
        revoked_at: Set(Some(chrono::Utc::now().into())),
        ..Default::default()
    }
    .update(&db)
    .await
    .unwrap();
    let (status, _) = ingress_post(
        &app,
        crate::controllers::graphql::GRAPHQL_HTTP_PATH,
        tenant.id,
        Some(&revoked),
        json!({"query":rollback}),
    )
    .await;
    assert!(
        status.is_client_error(),
        "revoked bearer cannot reach rollback"
    );
    let restored = ingress_graphql(&app, tenant.id, &operator, &rollback).await;
    let restored = graphql_data(&restored)["rollbackModuleTransition"].clone();
    assert_eq!(restored["targetInstallationId"], installed[0].to_string());
    assert_eq!(restored["sourceInstallationId"], installed[1].to_string());
    let replay = ingress_graphql(&app, tenant.id, &operator, &rollback).await;
    assert_eq!(graphql_data(&replay)["rollbackModuleTransition"], restored);
    ingress_serving(&app, tenant.id, &operator, installed[0]).await;

    for (event, expected) in [
        ("module.artifact.admitted", 2_i64),
        ("module.artifact.activated", 2),
        ("module.artifact.rolled_back", 1),
    ] {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS count FROM sys_events WHERE tenant_id=$1 AND event_type=$2",
                vec![tenant.id.into(), event.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "count").unwrap(), expected);
    }
    let counts = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT (SELECT COUNT(*) FROM module_artifact_installations WHERE tenant_id=$1) AS installations,
        (SELECT COUNT(*) FROM module_artifact_installations i JOIN module_artifact_admissions a ON i.installation_id=a.installation_id WHERE i.tenant_id=$1) AS admissions,
        (SELECT COUNT(*) FROM module_artifact_installations i JOIN rbac_artifact_permission_installations p ON i.installation_id=p.installation_id WHERE i.tenant_id=$1) AS permissions",
        vec![tenant.id.into()],
    )).await.unwrap().unwrap();
    for column in ["installations", "admissions", "permissions"] {
        assert_eq!(counts.try_get::<i64>("", column).unwrap(), 2, "{column}");
    }
    assert_eq!(
        owner
            .artifact_blob_store(storage)
            .published_digests()
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(pull_calls(&root), before_pulls + 2);
    assert_eq!(
        owner
            .publication()
            .published_artifact_contracts()
            .await
            .unwrap()
            .len(),
        2
    );
}
