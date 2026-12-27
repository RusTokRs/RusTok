//! Real SQLite owner transactions and immutable publication schema; signed
//! fixture documents are synthetic inputs, not real platform release tests.
use super::*;
use crate::{
    ModuleControlPlane, NATIVE_SERVER_CONFIG_MEDIA_TYPE, NATIVE_SERVER_LAYER_MEDIA_TYPE,
    NativeCandidateLeaseRequest, NativeServerBuildIdentity, NativeServerFile,
    NativeServerInventory, NativeServerPublicationCommand, native_build_input_set_digest,
    native_candidate_admission::tests::{
        candidate_with_target, install_lease_schema, intake, leases, setup, setup_on,
    },
};
use ed25519_dalek::{Signer, SigningKey};
use sea_orm::TransactionTrait;
use sea_orm_migration::SchemaManager;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

mod admission;
mod fixture;
use fixture::*;

#[test]
fn native_release_qualification_input_policy_is_exact_and_order_independent() {
    let root = input("rustok-server", "workspace", None, vec!["mod-blog".into()]);
    let registry = input(
        "dependency",
        "registry+https://github.com/rust-lang/crates.io-index",
        Some(sha256_digest(b"reviewed")),
        vec![],
    );
    let expected = native_build_input_set_digest(&[root.clone(), registry.clone()]).unwrap();
    assert_eq!(
        expected,
        native_build_input_set_digest(&[registry.clone(), root.clone()]).unwrap()
    );
    assert_ne!(
        expected,
        native_build_input_set_digest(std::slice::from_ref(&root)).unwrap()
    );
    let mut changed = registry.clone();
    changed.checksum = Some(sha256_digest(b"foreign"));
    assert_ne!(
        expected,
        native_build_input_set_digest(&[root.clone(), changed]).unwrap()
    );
    assert!(native_build_input_set_digest(&[root.clone(), root.clone()]).is_err());
    let mut invalid = registry;
    invalid.checksum = None;
    assert!(native_build_input_set_digest(&[root.clone(), invalid]).is_err());
    let mut invalid = root;
    invalid.features = vec!["b".into(), "a".into()];
    assert!(native_build_input_set_digest(&[invalid]).is_err());
}

#[tokio::test]
async fn native_release_qualification_native_release_handoff_owner_fences() {
    let (db, base_hash) = setup().await;
    owner_contract(db, base_hash).await;
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL server"]
async fn native_release_qualification_native_release_handoff_postgres_owner_contract() {
    let url = std::env::var("RUSTOK_NATIVE_RELEASE_TEST_DATABASE_URL")
        .expect("set explicit disposable PostgreSQL URL");
    let name = rustok_test_utils::unique_postgres_database_name("native_release_qualification");
    rustok_test_utils::postgres_fixture::with_postgres_database(
        &url,
        &name,
        |fixture| async move {
            let db = fixture.connection();
            let base_hash = setup_on(&db).await;
            owner_contract(db, base_hash).await;
            Ok::<_, sea_orm::DbErr>(())
        },
    )
    .await
    .unwrap();
}

async fn owner_contract(db: DatabaseConnection, base_hash: String) {
    use ModuleStaticDistributionRole as Role;
    install_lease_schema(&db).await;
    let migration = crate::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261226_000356_native_server_publications")
        .unwrap();
    migration.up(&SchemaManager::new(&db)).await.unwrap();
    let admission_migration = crate::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000357_native_release_admissions")
        .unwrap();
    admission_migration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tx = db.begin().await.unwrap();
    admission_migration
        .down(&SchemaManager::new(&tx))
        .await
        .unwrap();
    admission_migration
        .up(&SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let intent_migration = crate::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000359_native_server_publication_intents")
        .unwrap();
    intent_migration.up(&SchemaManager::new(&db)).await.unwrap();
    let bundle_intent = crate::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000360_native_release_bundle_intents")
        .unwrap();
    bundle_intent.up(&SchemaManager::new(&db)).await.unwrap();
    let cas = tempfile::tempdir().unwrap();
    let candidate = candidate_with_target(
        &db,
        cas.path(),
        &base_hash,
        4,
        Some("x86_64-unknown-linux-gnu".into()),
    )
    .await;
    intake(&db, cas.path(), true)
        .admit(candidate.clone())
        .await
        .unwrap();
    let request = NativeCandidateLeaseRequest {
        build_id: candidate.build_id,
        request_id: Uuid::new_v4(),
    };
    let work = leases(&db, cas.path(), Some(Uuid::new_v4()))
        .claim(request.clone())
        .await
        .unwrap();
    let source = work.source();
    let lease = work.lease();
    let plan = source.release_input().execution_plan();
    let key = SigningKey::from_bytes(&[9; 32]);
    let payload = b"fixture ELF bytes";
    let identity = NativeServerBuildIdentity {
        binding: source.admission().binding.clone(),
        overlay_digest: candidate.overlay_digest.clone(),
        lease_id: lease.lease_id,
        worker_id: lease.worker_id,
        target: plan.cargo_target.clone().unwrap(),
        source_lock_digest: sha256_digest(b"lock"),
        toolchain_digest: sha256_digest(b"toolchain"),
        publisher_config_digest: sha256_digest(b"publisher"),
        admin_assets_digest: None,
    };
    let inventory = NativeServerInventory::new(
        identity.clone(),
        vec![NativeServerFile {
            name: "rustok-server".into(),
            media_type: NATIVE_SERVER_LAYER_MEDIA_TYPE.into(),
            digest: sha256_digest(payload),
            bytes: payload.len() as u64,
            mode: 0o755,
        }],
    )
    .unwrap();
    let config = inventory.encode().unwrap();
    let manifest = serde_json::to_vec(&json!({
        "schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json",
        "artifactType":NATIVE_SERVER_LAYER_MEDIA_TYPE,
        "config":{"mediaType":NATIVE_SERVER_CONFIG_MEDIA_TYPE,"digest":sha256_digest(&config),"size":config.len()},
        "layers":[{"mediaType":NATIVE_SERVER_LAYER_MEDIA_TYPE,"digest":inventory.files[0].digest,"size":payload.len()}]
    })).unwrap();
    let artifact = reference(&manifest);
    let signature = key.sign(&crate::native_server_signature_payload(&artifact).unwrap());
    let publication_command = NativeServerPublicationCommand {
        attempt_id: uuid::Uuid::new_v4(),
        publication_id: Uuid::new_v4(),
        lease_request: request,
        lease_id: lease.lease_id,
        artifact: artifact.clone(),
        signature: reference(&signature.to_bytes()),
        policy_revision: "fixture-server-policy".into(),
    };
    let publication_authority = NativeServerPublicationAuthority {
        worker_id: lease.worker_id,
        policy_revision: publication_command.policy_revision.clone(),
        target: identity.target,
        source_lock_digest: identity.source_lock_digest,
        toolchain_digest: identity.toolchain_digest,
        publisher_config_digest: identity.publisher_config_digest,
        registry: artifact.registry.clone(),
        repository: artifact.repository.clone(),
        signer_identity: sha256_digest(key.verifying_key().as_bytes()),
        include_iggy: false,
    };
    let plane = ModuleControlPlane::new(db.clone());
    let publisher = plane.native_server_publication(
        PublicationAuthority(publication_authority.clone()),
        FixturePublicationVerifier {
            key: key.verifying_key(),
            manifest,
            config,
            signature,
            file: payload.to_vec(),
        },
        CasArchiveStore::new(cas.path().to_path_buf()).unwrap(),
    );
    let intent = crate::NativeServerPublicationIntent {
        attempt_id: publication_command.attempt_id,
        publication_id: publication_command.publication_id,
        lease_request: publication_command.lease_request.clone(),
        lease_id: publication_command.lease_id,
        policy_revision: publication_command.policy_revision.clone(),
        registry: publication_command.artifact.registry.clone(),
        repository: publication_command.artifact.repository.clone(),
        inventory: inventory.clone(),
    };
    publisher
        .reserve_publication(intent.clone())
        .await
        .unwrap()
        .validate_for(&intent)
        .unwrap();
    publisher.check_publication(intent).await.unwrap();
    let receipt = publisher
        .record_verified(publication_command.clone())
        .await
        .unwrap();
    assert_eq!(receipt.inventory, inventory);
    let entries = vec![
        input(
            "rustok-server",
            "workspace",
            None,
            plan.cargo_features.clone(),
        ),
        input(
            "dep",
            "registry+https://github.com/rust-lang/crates.io-index",
            Some(sha256_digest(b"reviewed package")),
            vec![],
        ),
    ];
    let build = SignedDocument::new(build_document(&receipt, plan, &entries), &key);
    let build_ref = NativeServerBuildEvidenceReference {
        artifact: build.artifact(),
        signature: build.signature_ref(),
    };
    let tests = SignedDocument::new(test_document(&receipt, plan, build_ref.clone()), &key);
    let command = NativeReleaseQualificationCommand {
        attempt_id: Uuid::new_v4(),
        context: candidate.context.clone(),
        build_id: candidate.build_id,
        publication_id: publication_command.publication_id,
        build_evidence: build_ref,
        test_evidence: NativeReleaseTestEvidenceReference {
            artifact: tests.artifact(),
            signature: tests.signature_ref(),
        },
    };
    let live = Arc::new(AtomicBool::new(true));
    let admission_live = Arc::new(AtomicBool::new(true));
    let publication_live = Arc::new(AtomicBool::new(true));
    let review = Review {
        authority: NativeReleaseQualificationAuthority {
            publication: publication_authority,
            policy_revision: "fixture-independent-release-policy".into(),
            reviewer_identity: "fixture-owner".into(),
            required_roles: vec![Role::Api, Role::Worker, Role::Registry],
            expected_build_inputs_digest: native_build_input_set_digest(&entries).unwrap(),
        },
        live: live.clone(),
        actor: command.context.actor_id,
        admission_live: admission_live.clone(),
        publication_live: publication_live.clone(),
    };
    let verifier = FixtureEvidenceVerifier {
        key: key.verifying_key(),
        build,
        tests,
        calls: Arc::new(AtomicUsize::new(0)),
        live: live.clone(),
        revoke: Arc::new(AtomicBool::new(false)),
        bundle: None,
        admission_live: admission_live.clone(),
        revoke_bundle: Arc::new(AtomicBool::new(false)),
        publication_live: publication_live.clone(),
        revoke_publication: Arc::new(AtomicBool::new(false)),
    };
    let service = |review: Review, verifier: FixtureEvidenceVerifier| {
        plane.native_release_qualification(
            review,
            verifier,
            CasArchiveStore::new(cas.path().to_path_buf()).unwrap(),
        )
    };
    let authority = service(review.clone(), verifier.clone());
    let first = authority.qualify(command.clone()).await.unwrap();
    assert_eq!(first.publication(), &receipt);
    assert_eq!(
        first.build_inputs_digest(),
        review.authority.expected_build_inputs_digest
    );
    assert_eq!(
        first
            .selected_roles()
            .roles
            .iter()
            .map(|r| r.role)
            .collect::<Vec<_>>(),
        review.authority.required_roles
    );
    assert_eq!(
        first.evidence_digest(),
        authority
            .qualify(command.clone())
            .await
            .unwrap()
            .evidence_digest()
    );
    let before = verifier.calls.load(Ordering::SeqCst);
    let mut wrong = command.clone();
    wrong.publication_id = Uuid::new_v4();
    assert!(authority.qualify(wrong).await.is_err());
    let mut wrong = command.clone();
    wrong.context.actor_id = Uuid::new_v4();
    assert!(authority.qualify(wrong).await.is_err());
    assert_eq!(verifier.calls.load(Ordering::SeqCst), before);
    let mut wrong = command.clone();
    wrong.test_evidence.signature = wrong.build_evidence.signature.clone();
    assert!(authority.qualify(wrong).await.is_err());
    // A different, cryptographically valid input set is rejected even
    // when both evidence documents are signed and mutually consistent.
    let mut foreign_entries = entries.clone();
    foreign_entries[1].checksum = Some(sha256_digest(b"unreviewed package"));
    let foreign_build = SignedDocument::new(build_document(&receipt, plan, &foreign_entries), &key);
    let foreign_build_ref = NativeServerBuildEvidenceReference {
        artifact: foreign_build.artifact(),
        signature: foreign_build.signature_ref(),
    };
    let foreign_tests = SignedDocument::new(
        test_document(&receipt, plan, foreign_build_ref.clone()),
        &key,
    );
    let mut foreign_command = command.clone();
    foreign_command.build_evidence = foreign_build_ref;
    foreign_command.test_evidence = NativeReleaseTestEvidenceReference {
        artifact: foreign_tests.artifact(),
        signature: foreign_tests.signature_ref(),
    };
    let mut foreign_verifier = verifier.clone();
    foreign_verifier.build = foreign_build;
    foreign_verifier.tests = foreign_tests;
    assert!(matches!(
        service(review.clone(), foreign_verifier)
            .qualify(foreign_command)
            .await,
        Err(NativeServerPublicationError::VerificationRejected)
    ));
    let mut wrong_review = review.clone();
    wrong_review.authority.expected_build_inputs_digest = sha256_digest(b"denied set");
    assert!(
        service(wrong_review, verifier.clone())
            .qualify(command.clone())
            .await
            .is_err()
    );
    let mut wrong_review = review.clone();
    wrong_review.authority.required_roles = vec![Role::AdminSsr];
    assert!(
        service(wrong_review, verifier.clone())
            .qualify(command.clone())
            .await
            .is_err()
    );
    let mut wrong_review = review.clone();
    wrong_review.authority.required_roles = vec![Role::Worker, Role::Api];
    assert!(
        service(wrong_review, verifier.clone())
            .qualify(command.clone())
            .await
            .is_err()
    );
    verifier.revoke.store(true, Ordering::SeqCst);
    assert!(matches!(
        authority.qualify(command.clone()).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    live.store(true, Ordering::SeqCst);
    assert!(authority.qualify(command.clone()).await.is_ok());
    // A successful qualification alone cannot acquire signing permission.
    publication_live.store(false, Ordering::SeqCst);
    let before = verifier.calls.load(Ordering::SeqCst);
    assert!(matches!(
        authority.prepare_bundle_publication(command.clone()).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    assert_eq!(verifier.calls.load(Ordering::SeqCst), before);
    publication_live.store(true, Ordering::SeqCst);
    // Revoke the independent publication grant during evidence verification.
    verifier.revoke_publication.store(true, Ordering::SeqCst);
    assert!(matches!(
        authority.prepare_bundle_publication(command.clone()).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    publication_live.store(true, Ordering::SeqCst);
    let permit = authority
        .prepare_bundle_publication(command.clone())
        .await
        .unwrap();
    assert_eq!(permit.payload(), first.bundle_payload());
    let mut rival = command.clone();
    rival.attempt_id = Uuid::new_v4();
    assert!(matches!(
        authority.prepare_bundle_publication(rival).await,
        Err(NativeServerPublicationError::ReleaseConflict)
    ));
    authority
        .ensure_bundle_publication_current(&permit)
        .await
        .unwrap();
    let calls = verifier.calls.load(Ordering::SeqCst);
    // Multiple side-effect fences do not repeat the expensive evidence transfer.
    authority
        .ensure_bundle_publication_current(&permit)
        .await
        .unwrap();
    assert_eq!(verifier.calls.load(Ordering::SeqCst), calls);
    publication_live.store(false, Ordering::SeqCst);
    assert!(matches!(
        authority.ensure_bundle_publication_current(&permit).await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    publication_live.store(true, Ordering::SeqCst);
    let mut changed = review.clone();
    changed.authority.policy_revision = "changed-release-policy".into();
    assert!(matches!(
        service(changed, verifier.clone())
            .ensure_bundle_publication_current(&permit)
            .await,
        Err(NativeServerPublicationError::Unauthorized)
    ));
    admission::check(
        &db,
        &plane,
        cas.path(),
        &review,
        &verifier,
        &key,
        &command,
        &first,
    )
    .await;
    // Publication permission cannot be reused after immutable admission,
    // even when the original private journal is absent.
    assert!(matches!(
        authority.prepare_bundle_publication(command.clone()).await,
        Err(NativeServerPublicationError::ReleaseConflict)
    ));
    assert!(matches!(
        authority.ensure_bundle_publication_current(&permit).await,
        Err(NativeServerPublicationError::ReleaseConflict)
    ));
    let tx = db.begin().await.unwrap();
    let error = admission_migration
        .down(&SchemaManager::new(&tx))
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("verified native release admissions require forward migration")
    );
    tx.rollback().await.unwrap();
    let active = crate::SeaOrmModuleCompositionService::active_snapshot_on(&db)
        .await
        .unwrap();
    assert_eq!(active.revision, 4);
    assert_eq!(active.manifest_hash, base_hash);
    db.execute_unprepared("UPDATE platform_state SET revision=5 WHERE id='active'")
        .await
        .unwrap();
    assert!(authority.qualify(command).await.is_err());
    assert!(
        authority
            .ensure_bundle_publication_current(&permit)
            .await
            .is_err()
    );
}
