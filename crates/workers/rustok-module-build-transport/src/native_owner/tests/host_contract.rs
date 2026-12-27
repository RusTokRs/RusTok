//! Actual mTLS transport against the host-composed production Modules owner
//! using disposable SQLite and local signed synthetic evidence. No production
//! registry, KMS, external build or installation occurs in this fixture.
use super::*;
use crate::native_owner_proto::{
    ClaimRequest, native_build_owner_service_server::NativeBuildOwnerService,
};
use rustok_build_source::CasArchiveStore;
use rustok_modules::*;
use rustok_worker_transport::WorkerAdmission;
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

mod auth;
mod fixture;
mod install;
mod registry;
mod signed;
use auth::{Auth, Grants, Resolver};
use signed::{Verifier, build_document, input, test_document};

#[tokio::test]
async fn native_owner_mtls_real_owner_claim_publish_ticket_and_admission() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let cas = tempfile::tempdir().unwrap();
    let candidate = fixture::candidate(&db, cas.path()).await;
    let worker = Uuid::new_v4();
    let context = ModuleCommandContext {
        actor_id: candidate.context.actor_id,
        tenant_id: None,
        trace_id: "host-selected-release".into(),
        correlation_id: Uuid::new_v4(),
        idempotency_key: Uuid::new_v4(),
    };
    let grants = Arc::new(Grants {
        worker,
        candidate: candidate.build_id,
        context: context.clone(),
        live: AtomicBool::new(true),
        signing: AtomicBool::new(true),
        admission: AtomicBool::new(true),
        policy: Mutex::new(None),
    });
    let tls = tls::TlsFixture::new();
    let resolver = Resolver {
        primary: tls.peer("worker"),
        other: tls.peer("other"),
        auth: Auth(grants.clone()),
        other_worker: Uuid::new_v4(),
    };
    let verifier = Arc::new(Verifier::new());
    let host = Arc::new(NativeBuildOwnerHost::new(
        ModuleControlPlane::new(db.clone()),
        resolver,
        verifier.clone(),
        CasArchiveStore::new(cas.path().to_path_buf()).unwrap(),
    ));
    let request = NativeCandidateLeaseRequest {
        build_id: candidate.build_id,
        request_id: Uuid::new_v4(),
    };
    // Missing TLS metadata is denied by the real transport before owner work.
    let direct = NativeBuildOwnerGrpcService::new(
        host.clone(),
        WorkerAdmission::new(1, Duration::from_secs(1)).unwrap(),
        WorkerAdmission::new(1, Duration::from_secs(1)).unwrap(),
    );
    assert_eq!(
        direct
            .claim(tonic::Request::new(ClaimRequest {
                request_json: serde_json::to_vec(&request).unwrap()
            }))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::Unauthenticated
    );
    let (endpoint, server) = tls.serve(host).await;
    let plaintext = tonic::transport::Endpoint::from_static("http://127.0.0.1:1");
    assert!(matches!(
        GrpcNativeBuildOwner::connect_with_tls(
            plaintext,
            &tls.client("worker"),
            Duration::from_secs(1)
        )
        .await,
        Err(NativeOwnerConnectError::InvalidConfiguration(_))
    ));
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
    // CA trust alone does not confer authorization; mismatched mapped worker
    // is rejected even though this fixture authorizer would return primary.
    assert_eq!(
        other.claim(request.clone()).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let work = primary.claim(request.clone()).await.unwrap();
    assert_eq!(work.lease.worker_id, worker);
    assert_eq!(work.binding.build_id, candidate.build_id);
    assert_eq!(work.overlay_digest, candidate.overlay_digest);
    assert_eq!(primary.claim(request.clone()).await.unwrap(), work);
    let mut tampered = work.clone();
    tampered.manifest_toml.push_str("\n# tampered");
    assert!(tampered.validate().is_err());
    let mut wrong = request.clone();
    wrong.build_id = Uuid::new_v4();
    assert_eq!(
        primary.claim(wrong).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );

    let (server_command, publication, inventory) =
        verifier.create_server(&work, request.clone(), false);
    let entries = vec![
        input(
            "rustok-server",
            "workspace",
            None,
            work.execution_plan.cargo_features.clone(),
        ),
        input(
            "dependency",
            "registry+https://github.com/rust-lang/crates.io-index",
            Some(sha2_local::digest(b"reviewed lock checksum")),
            vec![],
        ),
    ];
    *grants.policy.lock().unwrap() = Some(NativeReleaseQualificationAuthority {
        publication,
        policy_revision: "fixture-release-review".into(),
        reviewer_identity: "fixture-independent-owner".into(),
        required_roles: vec![
            ModuleStaticDistributionRole::Api,
            ModuleStaticDistributionRole::Worker,
            ModuleStaticDistributionRole::Registry,
        ],
        expected_build_inputs_digest: native_build_input_set_digest(&entries).unwrap(),
    });
    assert_eq!(
        other
            .record_server(server_command.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    let intent = server_intent(&server_command, inventory);
    assert_eq!(
        other
            .reserve_server(intent.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    assert!(primary.record_server(server_command.clone()).await.is_err());
    primary.reserve_server(intent.clone()).await.unwrap();
    primary.check_server(intent).await.unwrap();
    let receipt = primary.record_server(server_command.clone()).await.unwrap();
    assert_eq!(receipt.command, server_command);
    assert_eq!(
        primary.record_server(server_command).await.unwrap(),
        receipt
    );
    let (artifact, signature) =
        verifier.sign(build_document(&receipt, &work.execution_plan, &entries));
    let build = NativeServerBuildEvidenceReference {
        artifact,
        signature,
    };
    let (artifact, signature) =
        verifier.sign(test_document(&receipt, &work.execution_plan, build.clone()));
    let release = NativeOwnerReleaseRequest {
        attempt_id: Uuid::new_v4(),
        build_id: work.lease.build_id,
        publication_id: receipt.command.publication_id,
        release_request_id: context.idempotency_key,
        build_evidence: build,
        test_evidence: NativeReleaseTestEvidenceReference {
            artifact,
            signature,
        },
    };
    // An independently qualified and correctly signed payload still cannot
    // become an admission before the owner records the signing attempt.
    let qualification = NativeReleaseQualificationCommand {
        attempt_id: release.attempt_id,
        context: context.clone(),
        build_id: release.build_id,
        publication_id: release.publication_id,
        build_evidence: release.build_evidence.clone(),
        test_evidence: release.test_evidence.clone(),
    };
    let qualified = ModuleControlPlane::new(db.clone())
        .native_release_qualification(
            Auth(grants.clone()),
            verifier.clone(),
            CasArchiveStore::new(cas.path().to_owned()).unwrap(),
        )
        .qualify(qualification.clone())
        .await
        .unwrap();
    let payload = qualified.bundle_payload();
    let bytes = payload.encode().unwrap();
    let (artifact, signature) = verifier.sign(bytes.clone());
    let unreserved = NativeReleaseBundleReference {
        artifact,
        signature,
    };
    let error = primary
        .admit_bundle(NativeOwnerAdmitRequest {
            request: release.clone(),
            bundle: unreserved.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::FailedPrecondition);
    let forged = NativeReleaseAdmissionReceipt {
        command: NativeReleaseAdmissionCommand {
            qualification,
            bundle: unreserved,
        },
        bundle_payload: payload,
        payload_digest: sha2_local::digest(&bytes),
    };
    let error = db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::Sqlite,
        "INSERT INTO module_native_release_admissions (build_id,publication_id,admission_id,receipt_json) VALUES (?,?,?,?)",
        [release.build_id.to_string().into(), release.publication_id.to_string().into(), release.release_request_id.to_string().into(), serde_json::to_string(&forged).unwrap().into()],
    )).await.unwrap_err();
    assert!(error.to_string().contains("exact bundle signing intent"));
    let mut foreign = release.clone();
    foreign.release_request_id = Uuid::new_v4();
    assert_eq!(
        primary.prepare_bundle(foreign).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    grants.signing.store(false, Ordering::SeqCst);
    assert_eq!(
        primary
            .prepare_bundle(release.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    grants.signing.store(true, Ordering::SeqCst);

    // The real owner is waiting on external evidence verification. Renew
    // over the same client concurrently; no client lock or global verify
    // permit can pause the lease heartbeat.
    verifier.stall.store(true, Ordering::SeqCst);
    let preparing = tokio::spawn({
        let client = primary.clone();
        let release = release.clone();
        async move { client.prepare_bundle(release).await }
    });
    tokio::time::timeout(Duration::from_secs(3), verifier.entered.notified())
        .await
        .unwrap();
    let renewed = tokio::time::timeout(
        Duration::from_secs(3),
        primary.renew(NativeOwnerRenewRequest {
            request: request.clone(),
            lease_id: work.lease.lease_id,
            observed_expires_at_ms: work.lease.expires_at_ms,
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(renewed.expires_at_ms >= work.lease.expires_at_ms);
    verifier.resume.notify_one();
    let ticket = preparing.await.unwrap().unwrap();
    ticket.validate_for(&release).unwrap();
    assert_eq!(ticket.payload.publication, receipt);
    assert_eq!(ticket.lease_id, renewed.lease_id);
    assert_eq!(
        primary.prepare_bundle(release.clone()).await.unwrap(),
        ticket
    );
    primary.recheck_bundle(&ticket).await.unwrap();
    assert_eq!(
        other.recheck_bundle(&ticket).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    let mut tampered_ticket = ticket.clone();
    tampered_ticket.payload_digest = sha2_local::digest(b"foreign payload");
    assert_eq!(
        primary
            .recheck_bundle(&tampered_ticket)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    grants.signing.store(false, Ordering::SeqCst);
    assert_eq!(
        primary.recheck_bundle(&ticket).await.unwrap_err().code(),
        tonic::Code::PermissionDenied
    );
    grants.signing.store(true, Ordering::SeqCst);
    primary.recheck_bundle(&ticket).await.unwrap();
    let (artifact, signature) = verifier.sign(ticket.payload.encode().unwrap());
    let admit = NativeOwnerAdmitRequest {
        request: release.clone(),
        bundle: NativeReleaseBundleReference {
            artifact,
            signature,
        },
    };
    grants.admission.store(false, Ordering::SeqCst);
    assert_eq!(
        primary
            .admit_bundle(admit.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::PermissionDenied
    );
    grants.admission.store(true, Ordering::SeqCst);
    let admitted = primary.admit_bundle(admit.clone()).await.unwrap();
    assert_eq!(admitted.bundle_payload, ticket.payload);
    assert_eq!(admitted.request, release);
    let wire = serde_json::to_string(&admitted).unwrap();
    assert!(!wire.contains(&context.actor_id.to_string()));
    assert!(!wire.contains("host-selected-release"));

    assert_eq!(admitted.payload_digest, ticket.payload_digest);
    assert_eq!(primary.admit_bundle(admit).await.unwrap(), admitted);
    assert!(primary.recheck_bundle(&ticket).await.is_err());
    assert_eq!(
        primary.prepare_bundle(release).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition
    );
    let count: i64 = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT count(*) AS count FROM module_native_release_admissions",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap();
    assert_eq!(count, 1);
    let active = SeaOrmModuleCompositionService::active_snapshot_on(&db)
        .await
        .unwrap();
    assert_eq!(active.revision, 4);
    server.abort();
}

fn server_intent(
    command: &NativeServerPublicationCommand,
    inventory: NativeServerInventory,
) -> NativeServerPublicationIntent {
    NativeServerPublicationIntent {
        attempt_id: command.attempt_id,
        publication_id: command.publication_id,
        lease_request: command.lease_request.clone(),
        lease_id: command.lease_id,
        policy_revision: command.policy_revision.clone(),
        registry: command.artifact.registry.clone(),
        repository: command.artifact.repository.clone(),
        inventory,
    }
}
