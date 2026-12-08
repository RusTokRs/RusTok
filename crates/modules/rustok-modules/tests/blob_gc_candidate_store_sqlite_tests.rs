use chrono::{DateTime, Duration, Utc};
use rustok_core::MigrationSource;
use rustok_modules::{
    ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS, ArtifactAdmissionStore, ArtifactBlobGcCandidateState,
    ArtifactBlobGcCandidateStore, ArtifactBlobGcClaimOutcome, ArtifactBlobGcMarkOutcome,
    ModuleControlPlane, ModuleInstallationError, SeaOrmArtifactInstallationStore,
    StagedArtifactBlob, RetentionHoldKind, RetentionHoldRecord, RetentionHoldStore,
    RetentionTarget,
};
use rustok_storage::StorageRuntime;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup_test_db() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:blob_gc_candidate_test_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("sqlite in-memory connection");

    let manager = SchemaManager::new(&db);
    for migration in rustok_outbox::OutboxModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("outbox migration should apply");
    }
    for migration in rustok_modules::migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("migration should apply");
    }
    db
}

fn fixed_time() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-25T12:00:00Z")
        .expect("fixed time")
        .with_timezone(&Utc)
}

#[tokio::test]
async fn blob_gc_candidate_requires_grace_and_final_unreferenced_claim() {
    let db = setup_test_db().await;
    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let digest = format!("sha256:{}", "a".repeat(64));
    let first_seen = fixed_time();
    let grace_ends = first_seen + Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);

    let marked = store
        .mark_unreferenced_blob(&digest, first_seen, grace_ends)
        .await
        .expect("mark unreferenced blob");
    match marked {
        ArtifactBlobGcMarkOutcome::Marked(candidate) => {
            assert_eq!(candidate.state, ArtifactBlobGcCandidateState::Marked);
            assert_eq!(candidate.revision, 1);
            assert_eq!(candidate.first_seen_unreferenced_at, first_seen);
            assert_eq!(candidate.grace_ends_at, grace_ends);
        }
        other => panic!("expected marked candidate, got {other:?}"),
    }

    let early_claim = store
        .claim_unreferenced_blob_gc(&digest, first_seen + Duration::hours(1))
        .await
        .expect("early claim is evaluated");
    assert!(matches!(
        early_claim,
        ArtifactBlobGcClaimOutcome::GraceNotElapsed(_)
    ));

    // A reference that commits after the initial mark must revoke the
    // tombstone at final recheck instead of authorizing the external delete.
    let installation_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO module_artifact_installations \
         (installation_id, scope_kind, tenant_id, registry, repository, manifest_digest, \
          slug, version, payload_kind, runtime_abi, payload_digest, entrypoint, descriptor, \
          data_owner_id, settings_instance_id, dependency_graph_revision, \
          dependency_graph_digest, dependency_lock, installed_at) \
         VALUES (?1, 'tenant', ?2, 'local', 'modules/blob_gc', 'sha256:manifest', \
                 'blob_gc', '1.0.0', 'rhai', 'rustok:module/runtime@1', ?3, 'main', '{}', \
                 ?4, ?4, 1, 'sha256:lock', '{}', ?5)"
            .to_string(),
        vec![
            installation_id.to_string().into(),
            Uuid::new_v4().to_string().into(),
            digest.clone().into(),
            Uuid::new_v4().to_string().into(),
            first_seen.to_rfc3339().into(),
        ],
    ))
    .await
    .expect("seed installation reference");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO module_artifact_admissions \
         (stage_id, installation_id, payload_digest, media_type, size_bytes, \
          verification_evidence, status, revision, committed_at) \
         VALUES (?1, ?2, ?3, 'application/vnd.rustok.rhai', 1, '{}', 'admitted', 1, ?4)"
            .to_string(),
        vec![
            Uuid::new_v4().to_string().into(),
            installation_id.to_string().into(),
            digest.clone().into(),
            first_seen.to_rfc3339().into(),
        ],
    ))
    .await
    .expect("seed admission reference");

    let referenced_claim = store
        .claim_unreferenced_blob_gc(&digest, grace_ends)
        .await
        .expect("referenced final claim is evaluated");
    assert_eq!(
        referenced_claim,
        ArtifactBlobGcClaimOutcome::Referenced { revoked: true }
    );
    assert!(
        store
            .blob_gc_candidates()
            .await
            .expect("candidates after revocation")
            .is_empty()
    );

    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "DELETE FROM module_artifact_admissions WHERE payload_digest = ?1".to_string(),
        vec![digest.clone().into()],
    ))
    .await
    .expect("remove admission reference");

    let second_grace_ends = grace_ends + Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);
    assert!(matches!(
        store
            .mark_unreferenced_blob(&digest, grace_ends, second_grace_ends)
            .await
            .expect("remark unreferenced blob"),
        ArtifactBlobGcMarkOutcome::Marked(_)
    ));

    let claimed = match store
        .claim_unreferenced_blob_gc(&digest, second_grace_ends)
        .await
        .expect("claim after grace")
    {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("expected claimed candidate, got {other:?}"),
    };
    assert_eq!(claimed.state, ArtifactBlobGcCandidateState::Deleting);
    assert_eq!(claimed.revision, 3);
    assert_eq!(claimed.delete_started_at, Some(second_grace_ends));

    let concurrent_claim = store
        .claim_unreferenced_blob_gc(&digest, second_grace_ends + Duration::seconds(1))
        .await
        .expect("concurrent claim is fenced by the lease");
    assert!(matches!(
        concurrent_claim,
        ArtifactBlobGcClaimOutcome::ClaimInProgress(_)
    ));

    let stalled_claim = store
        .claim_unreferenced_blob_gc(&digest, second_grace_ends + Duration::days(1))
        .await
        .expect("expired claim cannot authorize a second unconditional delete");
    assert_eq!(stalled_claim, ArtifactBlobGcClaimOutcome::ClaimInProgress(claimed.clone()));
    let old_claim_revision = claimed.revision;
    assert!(
        !store
            .complete_blob_gc(&digest, claimed.revision - 1)
            .await
            .expect("stale completion is rejected")
    );
    assert!(
        store
            .complete_blob_gc(&digest, claimed.revision)
            .await
            .expect("claimed completion is recorded")
    );
    assert!(
        store
            .blob_gc_candidates()
            .await
            .expect("candidates after completion")
            .is_empty()
    );

    let third_grace_ends =
        second_grace_ends + Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);
    let reserved_stage = StagedArtifactBlob {
        stage_id: Uuid::new_v4(),
        digest: digest.clone(),
        media_type: "application/vnd.rustok.rhai".to_string(),
        size_bytes: 1,
        staging_object_key: None,
    };
    store
        .reserve_blob_publication(&reserved_stage, second_grace_ends)
        .await
        .expect("reserve publication after prior collection completed");
    assert_eq!(
        store
            .mark_unreferenced_blob(&digest, second_grace_ends, third_grace_ends)
            .await
            .expect("live publication reservation blocks marking"),
        ArtifactBlobGcMarkOutcome::Referenced
    );
    assert!(
        store
            .release_blob_publication_reservation(&reserved_stage)
            .await
            .expect("release publication reservation")
    );
    assert!(matches!(
        store
            .mark_unreferenced_blob(&digest, second_grace_ends, third_grace_ends)
            .await
            .expect("mark after reservation release"),
        ArtifactBlobGcMarkOutcome::Marked(_)
    ));
    let claimed = match store
        .claim_unreferenced_blob_gc(&digest, third_grace_ends)
        .await
        .expect("claim after reservation release")
    {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("expected claimed candidate, got {other:?}"),
    };
    assert!(claimed.revision > old_claim_revision);
    assert!(!store.complete_blob_gc(&digest, old_claim_revision).await.unwrap());
    let blocked_stage = StagedArtifactBlob {
        stage_id: Uuid::new_v4(),
        digest: digest.clone(),
        media_type: "application/vnd.rustok.rhai".to_string(),
        size_bytes: 1,
        staging_object_key: None,
    };
    assert!(matches!(
        store
            .reserve_blob_publication(&blocked_stage, third_grace_ends)
            .await,
        Err(ModuleInstallationError::AdmissionRevisionConflict(_))
    ));
    assert!(
        store
            .complete_blob_gc(&digest, claimed.revision)
            .await
            .expect("complete after blocked reservation")
    );
    assert!(
        store
            .blob_gc_candidates()
            .await
            .expect("candidates after final completion")
            .is_empty()
    );
}

#[tokio::test]
async fn blob_gc_and_durable_retention_hold_admission_are_mutually_exclusive() {
    let db = setup_test_db().await;
    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let digest = format!("sha256:{}", "b".repeat(64));
    let now = fixed_time();
    let grace = now + Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);
    assert!(matches!(
        store.mark_unreferenced_blob(&digest, now, grace).await.unwrap(),
        ArtifactBlobGcMarkOutcome::Marked(_)
    ));
    // A hold committed after the mark must defeat a final delete claim,
    // even when a caller's retention snapshot was taken before the hold.
    let hold = RetentionHoldRecord {
        hold_id: Uuid::new_v4(),
        target: RetentionTarget::OciReferrer {
            digest: format!("sha256:{}", "c".repeat(64)),
            subject_digest: digest.clone(),
        },
        kind: RetentionHoldKind::LegalHold { reference: "test".into() },
        created_at: now,
    };
    RetentionHoldStore::insert_hold(&db, &hold).await.unwrap();
    assert_eq!(
        store.claim_unreferenced_blob_gc(&digest, grace).await.unwrap(),
        ArtifactBlobGcClaimOutcome::Referenced { revoked: true }
    );
    assert_eq!(
        store.mark_unreferenced_blob(&digest, now, grace).await.unwrap(),
        ArtifactBlobGcMarkOutcome::Referenced
    );
    assert!(RetentionHoldStore::delete_hold(&db, hold.hold_id).await.unwrap());

    assert!(matches!(
        store.mark_unreferenced_blob(&digest, now, grace).await.unwrap(),
        ArtifactBlobGcMarkOutcome::Marked(_)
    ));
    let claim = match store.claim_unreferenced_blob_gc(&digest, grace).await.unwrap() {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("expected claim, got {other:?}"),
    };
    // A committed external-delete authority cannot be retroactively
    // cancelled by accepting a new hold, including a referrer subject.
    assert!(RetentionHoldStore::insert_hold(&db, &hold).await.is_err());
    let payload_hold = RetentionHoldRecord {
        hold_id: Uuid::new_v4(),
        target: RetentionTarget::AdmittedPayloadCas { digest: digest.clone() },
        ..hold
    };
    assert!(RetentionHoldStore::insert_hold(&db, &payload_hold).await.is_err());
    assert!(store.complete_blob_gc(&digest, claim.revision).await.unwrap());
}

#[tokio::test]
async fn data_object_gc_tenant_inventory_pages_past_persistent_early_candidates() {
    const PAGE_SIZE: u32 = 256;
    const TENANT_COUNT: u128 = 260;

    let db = setup_test_db().await;
    for value in 1..=TENANT_COUNT {
        let tenant_id = Uuid::from_u128(value);
        let candidate_id = Uuid::from_u128(10_000 + value);
        let data_owner_id = Uuid::from_u128(20_000 + value);
        let namespace_instance_id = Uuid::from_u128(30_000 + value);
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO module_artifact_data_object_gc_candidates \
             (candidate_id, tenant_id, data_owner_id, namespace_instance_id, policy_revision, storage_key, queued_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
                .to_string(),
            vec![
                candidate_id.to_string().into(),
                tenant_id.to_string().into(),
                data_owner_id.to_string().into(),
                namespace_instance_id.to_string().into(),
                1_i64.into(),
                format!("artifact-data/{value}").into(),
                fixed_time().to_rfc3339().into(),
            ],
        ))
        .await
        .expect("insert durable data-object GC candidate");
    }

    let gc =
        ModuleControlPlane::new(db.clone()).artifact_data_object_gc(StorageRuntime::in_memory());
    let first = gc
        .tenants_with_candidates_after(None, PAGE_SIZE)
        .await
        .expect("first tenant inventory page");
    assert_eq!(
        first,
        (1..=PAGE_SIZE as u128)
            .map(Uuid::from_u128)
            .collect::<Vec<_>>()
    );

    // Leave every first-page candidate in place (as an active retention hold
    // would). The exclusive cursor must still expose later tenants.
    let second = gc
        .tenants_with_candidates_after(first.last().copied(), PAGE_SIZE)
        .await
        .expect("second tenant inventory page");
    assert_eq!(
        second,
        ((PAGE_SIZE as u128 + 1)..=TENANT_COUNT)
            .map(Uuid::from_u128)
            .collect::<Vec<_>>()
    );
    assert!(
        gc.tenants_with_candidates_after(second.last().copied(), PAGE_SIZE)
            .await
            .expect("end of tenant inventory")
            .is_empty()
    );

    assert_eq!(
        gc.tenants_with_candidates_after(None, PAGE_SIZE)
            .await
            .expect("first page remains durable"),
        first
    );
    assert!(
        gc.tenants_with_candidates_after(Some(Uuid::nil()), PAGE_SIZE)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn permanent_gc_revision_rejects_reuse_reset_and_replacement() {
    let db = setup_test_db().await;
    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let digest = format!("sha256:{}", "b".repeat(64));
    let now = fixed_time();
    store.mark_unreferenced_blob(&digest, now, now).await.expect("mark");
    let claimed = match store.claim_unreferenced_blob_gc(&digest, now).await.expect("claim") {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("unexpected claim: {other:?}"),
    };
    assert!(store.complete_blob_gc(&digest, claimed.revision).await.expect("complete"));
    for sql in [
        "DELETE FROM module_artifact_blob_gc_revisions WHERE digest=?1",
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=0 WHERE digest=?1",
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=last_revision+2 WHERE digest=?1",
        "UPDATE module_artifact_blob_gc_revisions SET digest='other' WHERE digest=?1",
        "INSERT OR REPLACE INTO module_artifact_blob_gc_revisions VALUES (?1,0)",
    ] {
        assert!(db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(), sql, vec![digest.clone().into()]
        )).await.is_err(), "must reject {sql}");
    }
    let next = match store.mark_unreferenced_blob(&digest, now, now).await.expect("remark") {
        ArtifactBlobGcMarkOutcome::Marked(candidate) => candidate,
        other => panic!("unexpected mark: {other:?}"),
    };
    assert!(next.revision > claimed.revision);
    assert!(!store.complete_blob_gc(&digest, claimed.revision).await.expect("stale completion"));
}

#[tokio::test]
async fn cas_generation_identity_survives_retirement_and_excludes_duplicate_active_generation() {
    let db = setup_test_db().await;
    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let digest = format!("sha256:{}", "c".repeat(64));
    let now = fixed_time();
    store.mark_unreferenced_blob(&digest, now, now).await.expect("authority");
    let first = Uuid::new_v4().to_string();
    let second = Uuid::new_v4().to_string();
    let first_key = format!("module-artifact/objects/platform/generations/{first}");
    let second_key = format!("module-artifact/objects/platform/generations/{second}");
    for (id, key) in [(&first, &first_key), (&second, &second_key)] {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO module_artifact_blob_generations
             (generation_id,digest,storage_key,state) VALUES (?1,?2,?3,'reserved')",
            vec![id.clone().into(), digest.clone().into(), key.clone().into()],
        )).await.expect("reserve distinct physical key");
    }
    let publish = "UPDATE module_artifact_blob_generations SET state='published' WHERE generation_id=?1";
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(), publish, vec![first.clone().into()],
    )).await.expect("publish first generation");
    assert!(db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(), publish, vec![second.clone().into()],
    )).await.is_err());
    assert!(db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_generations SET state='retired',retired_claim_revision=1 WHERE generation_id=?1",
        vec![first.clone().into()],
    )).await.is_err(), "marked candidate is not a delete claim");
    let claim = match store.claim_unreferenced_blob_gc(&digest, now).await.expect("claim") {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("unexpected claim: {other:?}"),
    };
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_generations SET state='retired',retired_claim_revision=?1 WHERE generation_id=?2",
        vec![i64::try_from(claim.revision).expect("revision").into(), first.clone().into()],
    )).await.expect("retire physical identity");
    assert!(store.complete_blob_gc(&digest, claim.revision).await.expect("complete"));
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(), publish, vec![second.clone().into()],
    )).await.expect("publish fresh generation");
    for sql in [
        "DELETE FROM module_artifact_blob_generations WHERE generation_id=?1",
        "UPDATE module_artifact_blob_generations SET state='reserved',retired_claim_revision=NULL WHERE generation_id=?1",
        "UPDATE module_artifact_blob_generations SET storage_key='reused' WHERE generation_id=?1",
    ] {
        assert!(db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(), sql, vec![first.clone().into()],
        )).await.is_err(), "must reject {sql}");
    }
    assert!(db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT OR REPLACE INTO module_artifact_blob_generations
         (generation_id,digest,storage_key,state) VALUES (?1,?2,?3,'reserved')",
        vec![Uuid::new_v4().to_string().into(), digest.into(), first_key.into()],
    )).await.is_err(), "retired key must never be allocated again");
}

#[tokio::test]
async fn gc_fails_closed_when_candidate_and_authority_disagree() {
    let db = setup_test_db().await;
    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let digest = format!("sha256:{}", "d".repeat(64));
    let now = fixed_time();
    store.mark_unreferenced_blob(&digest, now, now).await.expect("mark");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=last_revision+1 WHERE digest=?1",
        vec![digest.clone().into()],
    )).await.expect("inject mismatched authority");
    assert!(store.blob_gc_candidates().await.is_err());
    assert!(store.claim_unreferenced_blob_gc(&digest, now).await.is_err());
    assert!(store.complete_blob_gc(&digest, 1).await.is_err());
}
