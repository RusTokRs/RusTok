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
