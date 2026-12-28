//! Actual owner database grants + actual authenticated TLS, independent of a
//! mock peer resolver. Signed evidence is the local Ed25519 fixture only.
use super::*;
use sea_orm::{DbBackend, Statement, TransactionTrait};
use std::time::{SystemTime, UNIX_EPOCH};

fn assignment(
    candidate: &NativeCandidateBuildAdmissionCommand,
    worker_id: Uuid,
    verifier: &Verifier,
) -> (NativeOwnerAssignment, Vec<NativeBuildInputPolicyEntry>) {
    let entries = vec![
        input("rustok-server", "workspace", None, vec!["mod-blog".into()]),
        input(
            "dependency",
            "registry+https://github.com/rust-lang/crates.io-index",
            Some(sha2_local::digest(b"reviewed lock checksum")),
            vec![],
        ),
    ];
    let authority = NativeReleaseQualificationAuthority {
        publication: NativeServerPublicationAuthority {
            worker_id,
            policy_revision: "fixture-server-policy".into(),
            target: "x86_64-unknown-linux-gnu".into(),
            source_lock_digest: sha2_local::digest(b"lock"),
            toolchain_digest: sha2_local::digest(b"toolchain"),
            publisher_config_digest: sha2_local::digest(b"publisher"),
            registry: "registry.fixture.invalid".into(),
            repository: "native/transport".into(),
            signer_identity: sha2_local::digest(verifier.key.verifying_key().as_bytes()),
            include_iggy: true,
        },
        policy_revision: "fixture-release-review".into(),
        reviewer_identity: "fixture-independent-owner".into(),
        required_roles: vec![
            ModuleStaticDistributionRole::Api,
            ModuleStaticDistributionRole::Worker,
            ModuleStaticDistributionRole::Registry,
        ],
        expected_build_inputs_digest: native_build_input_set_digest(&entries).unwrap(),
    };
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let assignment = NativeOwnerAssignment {
        identity: NativeOwnerAssignmentIdentity {
            build_id: candidate.build_id,
            lease_request_id: Uuid::new_v4(),
            publication_id: Uuid::new_v4(),
            expires_at_ms: now + 600_000,
            context: ModuleCommandContext {
                actor_id: candidate.context.actor_id,
                tenant_id: None,
                trace_id: "trusted-owner-assignment".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            authority,
        },
        grants: NativeOwnerGrants {
            lease: true,
            server_publication: true,
            qualification: true,
            bundle_publication: true,
            admission: true,
        },
    };
    (assignment, entries)
}

async fn run_registry(db: DatabaseConnection, expected_composition_match: bool) {
    let registry = NativeOwnerAuthorityRegistry::new(db.clone());
    assert!(registry.validate_ready().await.is_err());
    let cas = tempfile::tempdir().unwrap();
    let candidate = fixture::candidate(&db, cas.path()).await;
    registry.validate_ready().await.unwrap();
    // Empty downgrade/reapply uses the actual registered migration and
    // leaves the admitted candidate untouched. Later nonempty downgrade
    // must refuse rather than erase deployment authorization.
    let migration = rustok_modules::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000358_native_owner_assignments")
        .unwrap();
    let tx = db.begin().await.unwrap();
    migration
        .down(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(registry.validate_ready().await.is_err());
    let tx = db.begin().await.unwrap();
    migration
        .up(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    registry.validate_ready().await.unwrap();
    let intent_migration = rustok_modules::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000359_native_server_publication_intents")
        .unwrap();
    let tx = db.begin().await.unwrap();
    intent_migration
        .down(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(registry.validate_ready().await.is_err());
    let tx = db.begin().await.unwrap();
    intent_migration
        .up(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    registry.validate_ready().await.unwrap();
    let bundle_migration = rustok_modules::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000360_native_release_bundle_intents")
        .unwrap();
    let tx = db.begin().await.unwrap();
    bundle_migration
        .down(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(registry.validate_ready().await.is_err());
    let tx = db.begin().await.unwrap();
    bundle_migration
        .up(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    registry.validate_ready().await.unwrap();
    let install_migration = rustok_modules::migrations::migrations()
        .into_iter()
        .find(|m| m.name() == "m20261227_000361_native_release_install_grants")
        .unwrap();
    let tx = db.begin().await.unwrap();
    install_migration
        .down(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(registry.validate_ready().await.is_err());
    let tx = db.begin().await.unwrap();
    install_migration
        .up(&sea_orm_migration::SchemaManager::new(&tx))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    registry.validate_ready().await.unwrap();

    let tls = tls::TlsFixture::new();
    let peer = NativeOwnerPeerBinding {
        worker_id: Uuid::new_v4(),
        fingerprint: tls.peer("worker").as_str().to_owned(),
        enabled: true,
    };
    let rotated = NativeOwnerPeerBinding {
        fingerprint: tls.peer("other").as_str().to_owned(),
        ..peer.clone()
    };
    let verifier = Arc::new(Verifier::new());
    let (assignment, entries) = assignment(&candidate, peer.worker_id, &verifier);
    let original_grants = assignment.grants;
    let request = NativeCandidateLeaseRequest {
        build_id: candidate.build_id,
        request_id: assignment.identity.lease_request_id,
    };
    let host = Arc::new(NativeBuildOwnerHost::new(
        ModuleControlPlane::new(db.clone()),
        RegistryNativeOwnerResolver::new(registry.clone()),
        verifier.clone(),
        CasArchiveStore::new(cas.path().to_owned()).unwrap(),
    ));
    let (endpoint, task) = tls.serve(host).await;
    let primary = GrpcNativeBuildOwner::connect_with_tls(
        endpoint.clone(),
        &tls.client("worker"),
        Duration::from_secs(15),
    )
    .await
    .unwrap();
    let other = GrpcNativeBuildOwner::connect_with_tls(
        endpoint,
        &tls.client("other"),
        Duration::from_secs(15),
    )
    .await
    .unwrap();

    // No implicit grant from candidate, CA or certificate registration.
    assert_eq!(
        primary.claim(request.clone()).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    registry.register_peer(peer.clone()).await.unwrap();
    assert_eq!(
        primary.claim(request.clone()).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let mut expired = assignment.clone();
    expired.identity.expires_at_ms = 1;
    assert!(matches!(
        registry.assign(expired).await,
        Err(NativeOwnerRegistryError::Denied)
    ));
    assert_eq!(
        registry.assign(assignment.clone()).await.unwrap(),
        assignment
    );
    assert_eq!(
        registry.assign(assignment.clone()).await.unwrap(),
        assignment
    );
    let mut conflicting = assignment.clone();
    conflicting.identity.context.idempotency_key = Uuid::new_v4();
    assert!(matches!(
        registry.assign(conflicting).await,
        Err(NativeOwnerRegistryError::Conflict)
    ));
    assert_eq!(
        other.claim(request.clone()).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let mut wrong = request.clone();
    wrong.request_id = Uuid::new_v4();
    assert_eq!(
        primary.claim(wrong).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    // PostgreSQL row locks serialize a concurrent withdrawal with an actual
    // owner authorization transaction. The update must not settle while the
    // transaction still holds its authority.
    if db.get_database_backend() == DbBackend::Postgres {
        let authorizer = registry.resolve(&peer.fingerprint).await.unwrap();
        let held = db.begin().await.unwrap();
        assert_eq!(
            authorizer
                .authorize_native_candidate_lease(&held, &request)
                .await
                .unwrap(),
            peer.worker_id
        );
        let held_grants = NativeOwnerGrants {
            lease: false,
            ..original_grants
        };
        let registry2 = registry.clone();
        let build_id = candidate.build_id;
        let mut revocation = tokio::spawn(async move {
            registry2
                .change_grants(build_id, original_grants, held_grants)
                .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut revocation)
                .await
                .is_err()
        );
        held.commit().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), revocation)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            primary.claim(request.clone()).await.unwrap_err().code(),
            tonic::Code::PermissionDenied
        );
        registry
            .change_grants(candidate.build_id, held_grants, original_grants)
            .await
            .unwrap();
    }
    let work = primary.claim(request.clone()).await.unwrap();
    assert_eq!(work.lease.worker_id, peer.worker_id);
    let (mut command, policy, inventory) = verifier.create_server(&work, request.clone(), true);
    command.publication_id = assignment.identity.publication_id;
    assert_eq!(policy, assignment.identity.authority.publication);
    let mut wrong = command.clone();
    wrong.publication_id = Uuid::new_v4();
    assert_eq!(
        primary.record_server(wrong).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );

    let no_server = NativeOwnerGrants {
        server_publication: false,
        ..original_grants
    };
    registry
        .change_grants(candidate.build_id, original_grants, no_server)
        .await
        .unwrap();
    // An exact provisioning retry cannot restore withdrawn permissions.
    assert_eq!(
        registry.assign(assignment.clone()).await.unwrap().grants,
        no_server
    );
    assert_eq!(
        primary
            .record_server(command.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    registry
        .change_grants(candidate.build_id, no_server, original_grants)
        .await
        .unwrap();
    let intent = server_intent(&command, inventory.clone());
    // Lease is live and assignment is exact, but there is no reserving grant
    // or verified receipt without an independently authorized signing intent.
    assert!(primary.record_server(command.clone()).await.is_err());
    assert!(primary.check_server(intent.clone()).await.is_err());
    registry
        .change_grants(candidate.build_id, original_grants, no_server)
        .await
        .unwrap();
    assert_eq!(
        primary
            .reserve_server(intent.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    registry
        .change_grants(candidate.build_id, no_server, original_grants)
        .await
        .unwrap();
    let mut wrong_intent = intent.clone();
    wrong_intent.lease_request.request_id = Uuid::new_v4();
    assert_eq!(
        primary
            .reserve_server(wrong_intent)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    let mut wrong_inventory = intent.clone();
    wrong_inventory.inventory.identity.publisher_config_digest =
        sha2_local::digest(b"wrong config");
    assert!(primary.reserve_server(wrong_inventory).await.is_err());
    primary.reserve_server(intent.clone()).await.unwrap();
    primary.reserve_server(intent.clone()).await.unwrap();
    let mut other_attempt = intent.clone();
    other_attempt.attempt_id = Uuid::new_v4();
    assert!(primary.reserve_server(other_attempt.clone()).await.is_err());
    assert!(primary.check_server(other_attempt).await.is_err());
    let mut tampered = intent.clone();
    tampered.inventory.files[0].digest = sha2_local::digest(b"substituted executable");
    assert!(primary.check_server(tampered).await.is_err());
    registry
        .change_grants(candidate.build_id, original_grants, no_server)
        .await
        .unwrap();
    assert_eq!(
        primary
            .check_server(intent.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    // Heartbeat/claim remains permitted despite distinct server grant loss.
    primary.claim(request.clone()).await.unwrap();
    registry
        .change_grants(candidate.build_id, no_server, original_grants)
        .await
        .unwrap();
    primary.check_server(intent.clone()).await.unwrap();
    // Replace the entire owner host/service (including all in-memory ticket
    // caches). The durable attempt remains authoritative across restart.
    task.abort();
    let restarted = Arc::new(NativeBuildOwnerHost::new(
        ModuleControlPlane::new(db.clone()),
        RegistryNativeOwnerResolver::new(registry.clone()),
        verifier.clone(),
        CasArchiveStore::new(cas.path().to_owned()).unwrap(),
    ));
    let (endpoint, task) = tls.serve(restarted).await;
    let primary = GrpcNativeBuildOwner::connect_with_tls(
        endpoint.clone(),
        &tls.client("worker"),
        Duration::from_secs(15),
    )
    .await
    .unwrap();
    primary.check_server(intent.clone()).await.unwrap();
    let mut rival = intent.clone();
    rival.attempt_id = Uuid::new_v4();
    assert!(primary.reserve_server(rival).await.is_err());
    let mut wrong_command = command.clone();
    wrong_command.attempt_id = Uuid::new_v4();
    assert!(primary.record_server(wrong_command).await.is_err());
    let receipt = primary.record_server(command.clone()).await.unwrap();
    assert!(primary.check_server(intent.clone()).await.is_err());
    assert!(primary.reserve_server(intent).await.is_err());
    // The owner-durable intent is not a mutable ticket cache.
    assert!(
        db.execute_unprepared(
            "UPDATE module_native_server_publication_intents SET intent_json=intent_json"
        )
        .await
        .is_err()
    );
    assert!(
        db.execute_unprepared("DELETE FROM module_native_server_publication_intents")
            .await
            .is_err()
    );
    let count: i64 = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*) AS count FROM module_native_server_publication_intents",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap();
    assert_eq!(count, 1);
    let tx = db.begin().await.unwrap();
    assert!(
        intent_migration
            .down(&sea_orm_migration::SchemaManager::new(&tx))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();

    assert_eq!(primary.record_server(command).await.unwrap(), receipt);

    let (artifact, signature) =
        verifier.sign(build_document(&receipt, &work.execution_plan, &entries));
    let build = NativeServerBuildEvidenceReference {
        artifact,
        signature,
    };
    let mut test: NativeReleaseTestEvidence = serde_json::from_slice(&test_document(
        &receipt,
        &work.execution_plan,
        build.clone(),
    ))
    .unwrap();
    if !expected_composition_match {
        test.startup_probe.composition_hash = "b".repeat(64);
    }
    let (artifact, signature) = verifier.sign(test.encode().unwrap());
    let release = NativeOwnerReleaseRequest {
        attempt_id: Uuid::new_v4(),
        build_id: candidate.build_id,
        publication_id: assignment.identity.publication_id,
        release_request_id: assignment.identity.context.idempotency_key,
        build_evidence: build,
        test_evidence: NativeReleaseTestEvidenceReference {
            artifact,
            signature,
        },
    };
    let mut wrong = release.clone();
    wrong.release_request_id = Uuid::new_v4();
    assert_eq!(
        primary.prepare_bundle(wrong).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let no_sign = NativeOwnerGrants {
        bundle_publication: false,
        ..original_grants
    };
    registry
        .change_grants(candidate.build_id, original_grants, no_sign)
        .await
        .unwrap();
    assert_eq!(
        primary
            .prepare_bundle(release.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    registry
        .change_grants(candidate.build_id, no_sign, original_grants)
        .await
        .unwrap();
    let original_ticket = primary.prepare_bundle(release.clone()).await.unwrap();
    primary.recheck_bundle(&original_ticket).await.unwrap();
    let mut rival = release.clone();
    rival.attempt_id = Uuid::new_v4();
    assert_eq!(
        primary
            .prepare_bundle(rival.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    // Rebuild the owner and its ephemeral ticket cache. The exact durable
    // reservation still excludes a rival attempt, even without cached tickets.
    task.abort();
    let restarted = Arc::new(NativeBuildOwnerHost::new(
        ModuleControlPlane::new(db.clone()),
        RegistryNativeOwnerResolver::new(registry.clone()),
        verifier.clone(),
        CasArchiveStore::new(cas.path().to_owned()).unwrap(),
    ));
    let (endpoint, task) = tls.serve(restarted).await;
    let primary = GrpcNativeBuildOwner::connect_with_tls(
        endpoint.clone(),
        &tls.client("worker"),
        Duration::from_secs(15),
    )
    .await
    .unwrap();
    let other = GrpcNativeBuildOwner::connect_with_tls(
        endpoint,
        &tls.client("other"),
        Duration::from_secs(15),
    )
    .await
    .unwrap();
    assert!(primary.recheck_bundle(&original_ticket).await.is_err());
    assert_eq!(
        primary.prepare_bundle(rival).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
    let ticket = primary.prepare_bundle(release.clone()).await.unwrap();
    assert_ne!(ticket.ticket_id, original_ticket.ticket_id);
    assert_eq!(ticket.payload, original_ticket.payload);
    assert_eq!(ticket.payload_digest, original_ticket.payload_digest);
    primary.recheck_bundle(&ticket).await.unwrap();
    let (artifact, signature) = verifier.sign(ticket.payload.encode().unwrap());
    let admit = NativeOwnerAdmitRequest {
        request: release,
        bundle: NativeReleaseBundleReference {
            artifact,
            signature,
        },
    };

    let mut wrong_attempt = admit.clone();
    wrong_attempt.request.attempt_id = Uuid::new_v4();
    assert_eq!(
        primary
            .admit_bundle(wrong_attempt)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    for sql in [
        "UPDATE module_native_release_bundle_intents SET payload_digest=payload_digest",
        "DELETE FROM module_native_release_bundle_intents",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DbBackend::Sqlite {
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO module_native_release_bundle_intents SELECT * FROM module_native_release_bundle_intents").await.is_err());
    } else {
        assert!(
            db.execute_unprepared("TRUNCATE module_native_release_bundle_intents")
                .await
                .is_err()
        );
    }
    let tx = db.begin().await.unwrap();
    assert!(
        bundle_migration
            .down(&sea_orm_migration::SchemaManager::new(&tx))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();

    // Revocation in the real database invalidates an issued ticket and
    // admission authority independently. Rotation rejects the old leaf
    // even on an established mTLS channel, but the same worker may reclaim.
    let restricted = NativeOwnerGrants {
        bundle_publication: false,
        admission: false,
        ..original_grants
    };
    registry
        .change_grants(candidate.build_id, original_grants, restricted)
        .await
        .unwrap();
    assert_eq!(
        primary.recheck_bundle(&ticket).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    assert_eq!(
        primary
            .admit_bundle(admit.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    registry
        .change_peer(peer.clone(), rotated.clone())
        .await
        .unwrap();
    assert_eq!(
        primary.claim(request.clone()).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let rotated_work = other.claim(request.clone()).await.unwrap();
    assert_eq!(rotated_work.lease.lease_id, work.lease.lease_id);
    assert_eq!(
        other.recheck_bundle(&ticket).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    registry
        .change_grants(candidate.build_id, restricted, no_sign)
        .await
        .unwrap();
    let admitted = other.admit_bundle(admit.clone()).await.unwrap();
    assert_eq!(admitted.bundle_payload, ticket.payload);
    assert_eq!(other.admit_bundle(admit.clone()).await.unwrap(), admitted);
    // Even if admission authority remains, revoking the lease denies replay.
    let no_lease = NativeOwnerGrants {
        lease: false,
        ..no_sign
    };
    registry
        .change_grants(candidate.build_id, no_sign, no_lease)
        .await
        .unwrap();
    assert_eq!(
        other.admit_bundle(admit).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );

    // The revoked build lease is not installer authority. The independent
    // installation grant selects the already-admitted exact bundle and
    // verifies it again using the actual owner services.
    Box::pin(super::install::check_install(
        &db,
        cas.path(),
        &assignment,
        &admitted,
        verifier.clone(),
        expected_composition_match,
    ))
    .await;

    let count: i64 = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*) AS count FROM module_native_release_admissions",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap();
    assert_eq!(count, 1);
    let reserved: i64 = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*) AS count FROM module_native_release_bundle_intents",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap();
    assert_eq!(reserved, 1);
    assert_eq!(
        SeaOrmModuleCompositionService::active_snapshot_on(&db)
            .await
            .unwrap()
            .revision,
        4
    );
    // Database rejects loss or replacement of exact assignment identity.
    assert!(
        db.execute_unprepared("UPDATE module_native_owner_assignments SET identity_json='{}'")
            .await
            .is_err()
    );
    assert!(
        db.execute_unprepared("DELETE FROM module_native_owner_assignments")
            .await
            .is_err()
    );
    if db.get_database_backend() == DbBackend::Sqlite {
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO module_native_owner_assignments SELECT * FROM module_native_owner_assignments").await.is_err());
    }
    let tx = db.begin().await.unwrap();
    assert!(
        migration
            .down(&sea_orm_migration::SchemaManager::new(&tx))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    registry.validate_ready().await.unwrap();
    task.abort();
}

#[tokio::test]
async fn native_owner_registry_real_mtls_current_peer_assignment_and_revocation_sqlite() {
    run_registry(Database::connect("sqlite::memory:").await.unwrap(), true).await;
}

#[tokio::test]
#[ignore = "requires explicit disposable PostgreSQL database URL"]
async fn native_owner_registry_real_mtls_current_peer_assignment_and_revocation_postgres() {
    let url =
        std::env::var("RUSTOK_NATIVE_OWNER_TEST_POSTGRES").expect("disposable PostgreSQL URL");
    assert!(url.starts_with("postgres://") || url.starts_with("postgresql://"));
    run_registry(Database::connect(url).await.unwrap(), true).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn native_owner_install_probe_rejects_signed_composition_mismatch() {
    run_registry(Database::connect("sqlite::memory:").await.unwrap(), false).await;
}

/// Actual standalone owner process, actual provision/withdraw CLI, actual
/// public-key Cosign verifier construction and real mTLS claim/renew.
/// Registry publication itself is deliberately not attempted in this test.
#[tokio::test]
#[ignore = "requires separately built native owner host and pinned real Cosign executable"]
async fn native_owner_registry_actual_owner_host_process_and_operator_revocation() {
    use serde_json::json;
    use std::{path::PathBuf, process::Stdio};
    let executable =
        PathBuf::from(std::env::var_os("RUSTOK_NATIVE_OWNER_TEST_EXECUTABLE").unwrap());
    let cosign = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_OWNER_TEST_COSIGN").unwrap());
    let cosign_digest = std::env::var("RUSTOK_NATIVE_OWNER_TEST_COSIGN_DIGEST").unwrap();
    assert!(executable.is_absolute() && executable.is_file());
    assert!(cosign.is_absolute() && cosign.is_file());
    assert_eq!(
        sha2_local::digest(&std::fs::read(&cosign).unwrap()),
        cosign_digest
    );
    let temp = tempfile::tempdir().unwrap();
    let cas = temp.path().join("cas");
    std::fs::create_dir(&cas).unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        temp.path().join("owner.db").display()
    );
    let db = Database::connect(url.as_str()).await.unwrap();
    let candidate = fixture::candidate(&db, &cas).await;
    let tls = tls::TlsFixture::new();
    let peer = NativeOwnerPeerBinding {
        worker_id: Uuid::new_v4(),
        fingerprint: tls.peer("worker").as_str().into(),
        enabled: true,
    };
    let verifier = Verifier::new();
    let (mut assignment, _) = assignment(&candidate, peer.worker_id, &verifier);

    // Real Cosign public key and local trust root created without KMS,
    // private registry or external publication.
    let run_cosign = |args: &[&str]| {
        let result = std::process::Command::new(&cosign)
            .current_dir(temp.path())
            .env_clear()
            .env("HOME", temp.path())
            .env("COSIGN_PASSWORD", "")
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "Cosign fixture {}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    run_cosign(&["trusted-root", "create", "--out", "trust.json"]);
    run_cosign(&["generate-key-pair", "--output-key-prefix", "owner-test"]);
    let key = temp.path().join("owner-test.pub");
    let trust = temp.path().join("trust.json");
    let key_digest = sha2_local::digest(&std::fs::read(&key).unwrap());
    let root_digest = sha2_local::digest(&std::fs::read(&trust).unwrap());
    assignment.identity.authority.publication.signer_identity = key_digest.clone();

    let admin = |document: serde_json::Value, name: &str| {
        let path = temp.path().join(name);
        let bytes = serde_json::to_vec(
            &json!({"contract":"rustok.native-owner.authorization","command":document}),
        )
        .unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let mut process = tokio::process::Command::new(&executable);
        process
            .arg("authorize")
            .arg("--config")
            .arg(&path)
            .arg("--config-digest")
            .arg(sha2_local::digest(&bytes))
            .env_clear()
            .env("RUSTOK_NATIVE_OWNER_DATABASE_URL", &url)
            .kill_on_drop(true);
        async move {
            tokio::time::timeout(Duration::from_secs(10), process.output())
                .await
                .unwrap()
                .unwrap()
        }
    };
    let registered = admin(json!({"action":"register_peer","peer":peer}), "peer.json").await;
    assert!(
        registered.status.success(),
        "{}",
        String::from_utf8_lossy(&registered.stderr)
    );
    let assigned = admin(
        json!({"action":"assign","assignment":assignment}),
        "assign.json",
    )
    .await;
    assert!(
        assigned.status.success(),
        "{}",
        String::from_utf8_lossy(&assigned.stderr)
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let policy = &assignment.identity.authority.publication;
    let config = json!({
        "contract":"rustok.native-owner.host","cas_root":cas,"cosign_program":cosign,"cosign_digest":cosign_digest,
        "verification_timeout_ms":10000,"renewal_concurrency":1,"registry_credentials":{"mode":"anonymous"},
        "signature_policy":{
            "policy_revision":policy.policy_revision,"registry":policy.registry,"repository":policy.repository,
            "signer_identity":policy.signer_identity,"public_key_path":key,"public_key_digest":key_digest,
            "trusted_root_path":trust,"trusted_root_digest":root_digest,
            "require_transparency_log":false,"require_signed_timestamp":false,
        },
    });
    let host_config = temp.path().join("host.json");
    let bytes = serde_json::to_vec(&config).unwrap();
    std::fs::write(&host_config, &bytes).unwrap();
    let install_request = NativeReleaseInstallRequest {
        context: ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: None,
            trace_id: "fixture-install-review".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        build_id: candidate.build_id,
        admission_id: assignment.identity.context.idempotency_key,
        target_id: Uuid::new_v4(),
        expected_payload_digest: sha2_local::digest(b"not yet admitted"),
    };
    let grant = NativeReleaseInstallGrant {
        request: install_request.clone(),
        authority: assignment.identity.authority.clone(),
        expires_at_ms: assignment.identity.expires_at_ms,
    };
    let denied = admin(
        json!({"action":"approve_install","grant":grant}),
        "install-approve.json",
    )
    .await;
    assert!(!denied.status.success());
    let install_path = temp.path().join("install.json");
    let install_bytes = serde_json::to_vec(&json!({
        "contract":"rustok.native-owner.installation","host_config_path":host_config,
        "host_config_digest":sha2_local::digest(&bytes),"request":install_request,
    }))
    .unwrap();
    std::fs::write(&install_path, &install_bytes).unwrap();
    let denied = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(&executable)
            .arg("prepare-install")
            .arg("--config")
            .arg(&install_path)
            .arg("--config-digest")
            .arg(sha2_local::digest(&install_bytes))
            .env_clear()
            .env("RUSTOK_NATIVE_OWNER_DATABASE_URL", &url)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("native installation grant"));
    // The concrete staging command cannot download without the independent grant.
    let instance = temp.path().join("instance");
    let target = rustok_runtime::InstanceLayout::resolve(
        rustok_runtime::InstancePlacement {
            instance_id: install_request.target_id,
            root: instance.display().to_string(),
        },
        temp.path(),
    )
    .unwrap();
    rustok_runtime::prepare_instance_layout(&target).unwrap();
    let denied = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(&executable)
            .arg("stage-install")
            .arg("--config")
            .arg(&install_path)
            .arg("--config-digest")
            .arg(sha2_local::digest(&install_bytes))
            .arg("--instance-root")
            .arg(&instance)
            .env_clear()
            .env("RUSTOK_NATIVE_OWNER_DATABASE_URL", &url)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("native installation grant"));
    assert!(!target.deployment_cache().join("sha256").exists());
    for action in [
        "materialize-install",
        "probe-install",
        "prepare-local-install",
        "verify-bootstrap-install",
        "verify-imported-bootstrap-install",
    ] {
        let denied = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::process::Command::new(&executable)
                .arg(action)
                .arg("--config")
                .arg(&install_path)
                .arg("--config-digest")
                .arg(sha2_local::digest(&install_bytes))
                .arg("--instance-root")
                .arg(&instance)
                .env_clear()
                .env("RUSTOK_NATIVE_OWNER_DATABASE_URL", &url)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!denied.status.success());
        assert!(String::from_utf8_lossy(&denied.stderr).contains("native installation grant"));
    }
    assert!(!target.deployment_cache().join("sha256").exists());
    assert!(
        !target
            .platform_bundle(&install_request.expected_payload_digest)
            .unwrap()
            .exists()
    );
    let log = temp.path().join("host.log");
    let mut child = tokio::process::Command::new(&executable);
    child
        .arg("serve")
        .arg("--config")
        .arg(&host_config)
        .arg("--config-digest")
        .arg(sha2_local::digest(&bytes))
        .env_clear()
        .env("RUSTOK_NATIVE_OWNER_DATABASE_URL", &url)
        .env("RUSTOK_NATIVE_OWNER_LISTEN_ADDR", addr.to_string())
        .env(
            "RUSTOK_NATIVE_OWNER_SERVER_CERT_PEM",
            tls.file_path("server.pem"),
        )
        .env(
            "RUSTOK_NATIVE_OWNER_SERVER_KEY_PEM",
            tls.file_path("server.key"),
        )
        .env("RUSTOK_NATIVE_OWNER_CLIENT_CA_PEM", tls.file_path("ca.pem"))
        .env("RUSTOK_NATIVE_OWNER_REQUEST_TIMEOUT_MS", "30000")
        .env("RUSTOK_NATIVE_OWNER_ADMISSION_TIMEOUT_MS", "3000")
        .env("RUSTOK_NATIVE_OWNER_CONCURRENCY_LIMIT", "2")
        .env(
            "RUSTOK_NATIVE_OWNER_MAX_MESSAGE_SIZE",
            NATIVE_OWNER_MAX_MESSAGE_BYTES.to_string(),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(&log).unwrap()))
        .kill_on_drop(true);
    let mut child = child.spawn().unwrap();
    let endpoint = tonic::transport::Endpoint::from_shared(format!("https://{addr}")).unwrap();
    let client = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                panic!(
                    "owner host exited {status}: {}",
                    std::fs::read_to_string(&log).unwrap()
                );
            }
            if let Ok(client) = GrpcNativeBuildOwner::connect_with_tls(
                endpoint.clone(),
                &tls.client("worker"),
                Duration::from_secs(2),
            )
            .await
            {
                break client;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    let request = NativeCandidateLeaseRequest {
        build_id: candidate.build_id,
        request_id: assignment.identity.lease_request_id,
    };
    let work = client.claim(request.clone()).await.unwrap();
    let renewed = client
        .renew(NativeOwnerRenewRequest {
            request: request.clone(),
            lease_id: work.lease.lease_id,
            observed_expires_at_ms: work.lease.expires_at_ms,
        })
        .await
        .unwrap();
    assert_eq!(renewed.worker_id, peer.worker_id);
    let (mut command, _, inventory) = verifier.create_server(&work, request.clone(), true);
    command.publication_id = assignment.identity.publication_id;
    let intent = server_intent(&command, inventory);
    client.reserve_server(intent.clone()).await.unwrap();
    client.check_server(intent.clone()).await.unwrap();
    let no_server = NativeOwnerGrants {
        server_publication: false,
        ..assignment.grants
    };
    let grant_revoke = admin(
        json!({"action":"change_grants","build_id":candidate.build_id,
        "expected":assignment.grants,"desired":no_server}),
        "server-revoke.json",
    )
    .await;
    assert!(
        grant_revoke.status.success(),
        "{}",
        String::from_utf8_lossy(&grant_revoke.stderr)
    );
    assert_eq!(
        client.check_server(intent).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let renewed = client
        .renew(NativeOwnerRenewRequest {
            request: request.clone(),
            lease_id: renewed.lease_id,
            observed_expires_at_ms: renewed.expires_at_ms,
        })
        .await
        .unwrap();
    let disabled = NativeOwnerPeerBinding {
        enabled: false,
        ..peer.clone()
    };
    let revoke = admin(
        json!({"action":"change_peer","expected":peer,"desired":disabled}),
        "revoke.json",
    )
    .await;
    assert!(
        revoke.status.success(),
        "{}",
        String::from_utf8_lossy(&revoke.stderr)
    );
    assert_eq!(
        client
            .renew(NativeOwnerRenewRequest {
                request: request.clone(),
                lease_id: renewed.lease_id,
                observed_expires_at_ms: renewed.expires_at_ms
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    let replay = admin(json!({"action":"register_peer","peer":peer}), "replay.json").await;
    assert!(
        !replay.status.success(),
        "provision replay must not reenable revoked leaf"
    );
    assert_eq!(
        client.claim(request).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    child.kill().await.unwrap();
}
