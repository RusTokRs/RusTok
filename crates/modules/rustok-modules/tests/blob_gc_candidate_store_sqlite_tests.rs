use chrono::{DateTime, Duration, Utc};
use object_store::{ObjectStoreExt, path::Path};
use rustok_core::MigrationSource;
use rustok_modules::{
    ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS, ArtifactAdmissionStore, ArtifactBlobGcCandidateState,
    ArtifactBlobGcCandidateStore, ArtifactBlobGcClaimOutcome, ArtifactBlobGcMarkOutcome,
    ArtifactBlobRetentionPolicy, ModuleControlPlane, ModuleInstallationError, RetentionHoldKind,
    RetentionHoldRecord, RetentionHoldStore, RetentionTarget, SeaOrmArtifactInstallationStore,
    StagedArtifactBlob,
};
use rustok_modules::{ArtifactBlobStore, DurableArtifactBlobStore, StorageArtifactBlobStore};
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
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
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
    assert_eq!(
        stalled_claim,
        ArtifactBlobGcClaimOutcome::ClaimInProgress(claimed.clone())
    );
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
    assert!(
        !store
            .complete_blob_gc(&digest, old_claim_revision)
            .await
            .unwrap()
    );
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
        store
            .mark_unreferenced_blob(&digest, now, grace)
            .await
            .unwrap(),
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
        kind: RetentionHoldKind::LegalHold {
            reference: "test".into(),
        },
        created_at: now,
    };
    RetentionHoldStore::insert_hold(&db, &hold).await.unwrap();
    assert_eq!(
        store
            .claim_unreferenced_blob_gc(&digest, grace)
            .await
            .unwrap(),
        ArtifactBlobGcClaimOutcome::Referenced { revoked: true }
    );
    assert_eq!(
        store
            .mark_unreferenced_blob(&digest, now, grace)
            .await
            .unwrap(),
        ArtifactBlobGcMarkOutcome::Referenced
    );
    assert!(
        RetentionHoldStore::delete_hold(&db, hold.hold_id)
            .await
            .unwrap()
    );

    assert!(matches!(
        store
            .mark_unreferenced_blob(&digest, now, grace)
            .await
            .unwrap(),
        ArtifactBlobGcMarkOutcome::Marked(_)
    ));
    let claim = match store
        .claim_unreferenced_blob_gc(&digest, grace)
        .await
        .unwrap()
    {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("expected claim, got {other:?}"),
    };
    // A committed external-delete authority cannot be retroactively
    // cancelled by accepting a new hold, including a referrer subject.
    assert!(RetentionHoldStore::insert_hold(&db, &hold).await.is_err());
    let payload_hold = RetentionHoldRecord {
        hold_id: Uuid::new_v4(),
        target: RetentionTarget::AdmittedPayloadCas {
            digest: digest.clone(),
        },
        ..hold
    };
    assert!(
        RetentionHoldStore::insert_hold(&db, &payload_hold)
            .await
            .is_err()
    );
    assert!(
        store
            .complete_blob_gc(&digest, claim.revision)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn published_blob_gc_uses_the_persisted_cas_hold_projection() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let store = owner.installation();
    let subject = format!("sha256:{}", "a".repeat(64));
    let referrer = format!("sha256:{}", "b".repeat(64));
    let unrelated = format!("sha256:{}", "c".repeat(64));
    let now = Utc::now();
    for (digest, grace) in [
        (&subject, now - Duration::days(1)),
        (&unrelated, now + Duration::days(1)),
    ] {
        assert!(matches!(
            store
                .mark_unreferenced_blob(digest, now - Duration::days(2), grace)
                .await
                .unwrap(),
            ArtifactBlobGcMarkOutcome::Marked(_)
        ));
    }
    let hold = RetentionHoldRecord {
        hold_id: Uuid::new_v4(),
        target: RetentionTarget::OciReferrer {
            digest: referrer.clone(),
            subject_digest: subject.clone(),
        },
        kind: RetentionHoldKind::ActiveRolloutWindow {
            operation_id: Uuid::new_v4(),
            expires_at: now - Duration::hours(1),
        },
        created_at: now - Duration::days(2),
    };
    RetentionHoldStore::insert_hold(&db, &hold).await.unwrap();
    db.execute_unprepared(
        r#"INSERT INTO module_retention_holds
           (hold_id, target_type, target_identity, target, kind, created_at)
           VALUES ('c0030510-b393-40d0-8622-f2343eeec544', 'diagnostic_log', 'unrelated',
                   '{"target_type":"DiagnosticLog"}', '{"unknown_kind":{}}',
                   '2024-01-01T00:00:00.000+00:00')"#,
    )
    .await
    .unwrap();

    let policy = owner.artifact_blob_retention_policy().await.unwrap();
    assert_eq!(policy.held_digest_count(), 2);
    assert!(!policy.may_delete(&subject).await.unwrap());
    assert!(!policy.may_delete(&referrer).await.unwrap());
    let report = owner
        .artifact_blob_reconciler(StorageRuntime::in_memory())
        .reconcile_published_blobs(&policy)
        .await
        .unwrap();
    assert_eq!(report.retained_by_policy, 1);
    assert_eq!(report.pending_grace, 1);
    assert_eq!(report.revoked, 0);
    assert_eq!(report.deleted, 0);
    assert_eq!(store.blob_gc_candidates().await.unwrap().len(), 2);

    assert!(
        RetentionHoldStore::delete_hold(&db, hold.hold_id)
            .await
            .unwrap()
    );
    let refreshed = owner.artifact_blob_retention_policy().await.unwrap();
    assert!(refreshed.may_delete(&subject).await.unwrap());
    assert!(refreshed.may_delete(&referrer).await.unwrap());

    // A recognized CAS target with an incomplete identity must not grant an
    // empty or partially decoded retention policy.
    db.execute_unprepared(
        r#"INSERT INTO module_retention_holds
           (hold_id, target_type, target_identity, target, kind, created_at)
           VALUES ('1f4e3bac-b1f2-4c95-9015-6d3ad99cf895', 'oci_referrer', 'incomplete',
                   '{"target_type":"OciReferrer","identity":{}}', '{"unknown_kind":{}}',
                   '2024-01-01T00:00:00.000+00:00')"#,
    )
    .await
    .unwrap();
    assert!(owner.artifact_blob_retention_policy().await.is_err());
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
    store
        .mark_unreferenced_blob(&digest, now, now)
        .await
        .expect("mark");
    let claimed = match store
        .claim_unreferenced_blob_gc(&digest, now)
        .await
        .expect("claim")
    {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("unexpected claim: {other:?}"),
    };
    assert!(
        store
            .complete_blob_gc(&digest, claimed.revision)
            .await
            .expect("complete")
    );
    for sql in [
        "DELETE FROM module_artifact_blob_gc_revisions WHERE digest=?1",
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=0 WHERE digest=?1",
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=last_revision+2 WHERE digest=?1",
        "UPDATE module_artifact_blob_gc_revisions SET digest='other' WHERE digest=?1",
        "INSERT OR REPLACE INTO module_artifact_blob_gc_revisions VALUES (?1,0)",
    ] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                sql,
                vec![digest.clone().into()]
            ))
            .await
            .is_err(),
            "must reject {sql}"
        );
    }
    let next = match store
        .mark_unreferenced_blob(&digest, now, now)
        .await
        .expect("remark")
    {
        ArtifactBlobGcMarkOutcome::Marked(candidate) => candidate,
        other => panic!("unexpected mark: {other:?}"),
    };
    assert!(next.revision > claimed.revision);
    assert!(
        !store
            .complete_blob_gc(&digest, claimed.revision)
            .await
            .expect("stale completion")
    );
}

#[tokio::test]
async fn cas_generation_identity_survives_retirement_and_excludes_duplicate_active_generation() {
    let db = setup_test_db().await;
    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let digest = format!("sha256:{}", "c".repeat(64));
    let now = fixed_time();
    store
        .mark_unreferenced_blob(&digest, now, now)
        .await
        .expect("authority");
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
        ))
        .await
        .expect("reserve distinct physical key");
    }
    let publish =
        "UPDATE module_artifact_blob_generations SET state='published' WHERE generation_id=?1";
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        publish,
        vec![first.clone().into()],
    ))
    .await
    .expect("publish first generation");
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            publish,
            vec![second.clone().into()],
        ))
        .await
        .is_err()
    );
    assert!(db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_generations SET state='retired',retired_claim_revision=1 WHERE generation_id=?1",
        vec![first.clone().into()],
    )).await.is_err(), "marked candidate is not a delete claim");
    assert_eq!(
        store
            .claim_unreferenced_blob_gc(&digest, now)
            .await
            .expect("legacy GC blocked"),
        ArtifactBlobGcClaimOutcome::Referenced { revoked: true },
    );
    // Simulate a crash after a generation-bound claim/retirement commits,
    // with the physical bytes already absent. A legacy completion must
    // not clear the claim, even with its exact revision.
    let now_text = now.format("%Y-%m-%dT%H:%M:%S%.3f+00:00").to_string();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=last_revision+1 WHERE digest=?1",
        vec![digest.clone().into()],
    )).await.expect("fixture mark revision");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO module_artifact_blob_gc_candidates
         (digest,first_seen_unreferenced_at,grace_ends_at,state,revision,delete_started_at,created_at,updated_at,generation_id)
         VALUES (?1,?2,?2,'marked',2,NULL,?2,?2,?3)",
        vec![digest.clone().into(), now_text.clone().into(), first.clone().into()],
    )).await.expect("fixture generation mark");
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE module_artifact_blob_gc_candidates SET generation_id=NULL WHERE digest=?1",
            vec![digest.clone().into()],
        ))
        .await
        .is_err(),
        "physical binding cannot be reset"
    );
    assert!(db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT OR REPLACE INTO module_artifact_blob_gc_candidates
         (digest,first_seen_unreferenced_at,grace_ends_at,state,revision,delete_started_at,created_at,updated_at)
         VALUES (?1,?2,?2,'marked',2,NULL,?2,?2)",
        vec![digest.clone().into(), now_text.clone().into()],
    )).await.is_err(), "physical binding cannot be replaced by a legacy mark");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=last_revision+1 WHERE digest=?1",
        vec![digest.clone().into()],
    )).await.expect("fixture claim revision");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_gc_candidates
         SET state='deleting',revision=3,delete_started_at=?2,updated_at=?2 WHERE digest=?1",
        vec![digest.clone().into(), now_text.into()],
    ))
    .await
    .expect("fixture generation claim");
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            publish,
            vec![second.clone().into()],
        ))
        .await
        .is_err(),
        "publication must remain blocked while collection is outstanding"
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "DELETE FROM module_artifact_blob_gc_candidates WHERE digest=?1",
            vec![digest.clone().into()],
        ))
        .await
        .is_err(),
        "cannot clear a generation claim before retirement"
    );
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_generations SET state='retired',retired_claim_revision=3 WHERE generation_id=?1",
        vec![first.clone().into()],
    )).await.expect("retire physical identity");
    assert!(
        !store
            .complete_blob_gc(&digest, 3)
            .await
            .expect("legacy completion blocked")
    );
    assert!(matches!(
        store
            .claim_unreferenced_blob_gc(&digest, now + Duration::days(1))
            .await
            .unwrap(),
        ArtifactBlobGcClaimOutcome::ClaimInProgress(_)
    ));
    let owner = ModuleControlPlane::new(db.clone());
    let blobs = owner.artifact_blob_generation_store(StorageRuntime::in_memory());
    let report = blobs
        .reconcile_generation_blobs(&rustok_modules::SeaOrmArtifactBlobRetentionPolicy::default())
        .await
        .expect("recover missing retired bytes");
    assert_eq!(report.deleted, 1);
    assert_eq!(
        blobs
            .reconcile_generation_blobs(
                &rustok_modules::SeaOrmArtifactBlobRetentionPolicy::default()
            )
            .await
            .unwrap()
            .scanned,
        0
    );
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        publish,
        vec![second.clone().into()],
    ))
    .await
    .expect("publish fresh generation");
    for sql in [
        "DELETE FROM module_artifact_blob_generations WHERE generation_id=?1",
        "UPDATE module_artifact_blob_generations SET state='reserved',retired_claim_revision=NULL WHERE generation_id=?1",
        "UPDATE module_artifact_blob_generations SET storage_key='reused' WHERE generation_id=?1",
    ] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                sql,
                vec![first.clone().into()],
            ))
            .await
            .is_err(),
            "must reject {sql}"
        );
    }
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT OR REPLACE INTO module_artifact_blob_generations
         (generation_id,digest,storage_key,state) VALUES (?1,?2,?3,'reserved')",
            vec![
                Uuid::new_v4().to_string().into(),
                digest.into(),
                first_key.into()
            ],
        ))
        .await
        .is_err(),
        "retired key must never be allocated again"
    );
}

#[tokio::test]
async fn gc_fails_closed_when_candidate_and_authority_disagree() {
    let db = setup_test_db().await;
    let store = SeaOrmArtifactInstallationStore::new(db.clone());
    let digest = format!("sha256:{}", "d".repeat(64));
    let now = fixed_time();
    store
        .mark_unreferenced_blob(&digest, now, now)
        .await
        .expect("mark");
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_blob_gc_revisions SET last_revision=last_revision+1 WHERE digest=?1",
        vec![digest.clone().into()],
    )).await.expect("inject mismatched authority");
    assert!(store.blob_gc_candidates().await.is_err());
    assert!(
        store
            .claim_unreferenced_blob_gc(&digest, now)
            .await
            .is_err()
    );
    assert!(store.complete_blob_gc(&digest, 1).await.is_err());
}

#[tokio::test]
async fn generation_publication_requires_live_reservation_and_reads_only_active_verified_bytes() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let storage = StorageRuntime::in_memory();
    let legacy_storage = StorageRuntime::in_memory();
    let blobs = owner
        .artifact_blob_generation_store_with_separate_storage(
            legacy_storage.clone(),
            storage.clone(),
        )
        .unwrap();
    let legacy = StorageArtifactBlobStore::new(legacy_storage.clone());
    let store = owner.installation();
    let payload = b"generation-bound payload";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    legacy
        .put_verified(&digest, payload)
        .await
        .expect("legacy fixture");
    assert!(
        blobs.get_verified(&digest).await.is_err(),
        "no legacy fallback"
    );
    let staged = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .expect("stage");
    let staging_key = Path::from(staged.staging_object_key.as_deref().unwrap());
    assert!(legacy_storage.objects.head(&staging_key).await.is_ok());
    assert!(storage.objects.head(&staging_key).await.is_err());
    assert!(blobs.publish(&staged).await.is_err(), "unreserved stage");
    store
        .reserve_blob_publication(&staged, Utc::now())
        .await
        .expect("reserve");
    blobs.publish(&staged).await.expect("publish generation");
    assert!(legacy_storage.objects.head(&staging_key).await.is_err());
    assert_eq!(blobs.get_verified(&digest).await.expect("read"), payload);
    let key = format!(
        "module-artifact/objects/platform/generations/{}",
        staged.stage_id
    );
    assert!(
        legacy_storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_err()
    );
    assert_eq!(
        storage
            .objects
            .get(&Path::from(key.as_str()))
            .await
            .expect("physical bytes")
            .bytes()
            .await
            .expect("body")
            .as_ref(),
        payload,
    );
    store
        .release_blob_publication_reservation(&staged)
        .await
        .expect("release");
    let duplicate = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .expect("stage duplicate");
    store
        .reserve_blob_publication(&duplicate, Utc::now())
        .await
        .expect("reserve duplicate");
    blobs.publish(&duplicate).await.expect("deduplicate");
    store
        .release_blob_publication_reservation(&duplicate)
        .await
        .expect("release duplicate");
    assert!(
        storage
            .objects
            .head(&Path::from(format!(
                "module-artifact/objects/platform/generations/{}",
                duplicate.stage_id
            )))
            .await
            .is_err()
    );
    let now = Utc::now();
    assert_eq!(
        store
            .mark_unreferenced_blob(&digest, now, now + Duration::hours(24))
            .await
            .expect("legacy GC must not claim"),
        ArtifactBlobGcMarkOutcome::Referenced
    );
    assert!(blobs.delete(&digest).await.is_err());
    assert!(blobs.published_digests().await.is_err());
    assert!(blobs.put_verified(&digest, payload).await.is_err());
    storage
        .objects
        .delete(&Path::from(key.as_str()))
        .await
        .expect("inject lost active bytes");
    assert!(
        blobs.get_verified(&digest).await.is_err(),
        "missing generation cannot fall back"
    );
    let retry = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .expect("retry stage");
    store
        .reserve_blob_publication(&retry, Utc::now())
        .await
        .expect("retry reservation");
    assert!(
        blobs.publish(&retry).await.is_err(),
        "missing active generation must not be recreated"
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn generation_collision_is_permanent_and_expired_reservation_cannot_publish() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db);
    let storage = StorageRuntime::in_memory();
    let blobs = owner.artifact_blob_generation_store(storage.clone());
    let store = owner.installation();
    let payload = b"collision fixture";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    let expired = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .expect("stage");
    store
        .reserve_blob_publication(&expired, Utc::now() - Duration::hours(2))
        .await
        .expect("expired lease fixture");
    assert!(blobs.publish(&expired).await.is_err());
    let staged = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .expect("stage");
    store
        .reserve_blob_publication(&staged, Utc::now())
        .await
        .expect("reserve");
    let key = Path::from(format!(
        "module-artifact/objects/platform/generations/{}",
        staged.stage_id
    ));
    storage
        .objects
        .put(&key, payload.to_vec().into())
        .await
        .expect("inject collision");
    assert!(
        blobs.publish(&staged).await.is_err(),
        "matching bytes do not prove allocation ownership"
    );
    storage
        .objects
        .delete(&key)
        .await
        .expect("remove injected object");
    assert!(
        blobs.publish(&staged).await.is_err(),
        "allocated key cannot be retried"
    );
    assert!(storage.objects.head(&key).await.is_err());
    assert!(blobs.get_verified(&digest).await.is_err());
}

#[tokio::test]
async fn generation_gc_collects_exact_key_and_never_touches_a_republished_digest() {
    use rustok_modules::{
        ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure,
        SeaOrmArtifactBlobRetentionPolicy,
    };
    use std::sync::{Arc, Mutex};

    struct Clock(Mutex<DateTime<Utc>>);
    impl ControlPlaneClock for Clock {
        fn now(&self) -> DateTime<Utc> {
            *self.0.lock().unwrap()
        }
    }
    struct Ids;
    impl ControlPlaneIdGenerator for Ids {
        fn new_id(&self) -> Uuid {
            Uuid::new_v4()
        }
    }

    let db = setup_test_db().await;
    let clock = Arc::new(Clock(Mutex::new(fixed_time())));
    let owner = ModuleControlPlane::with_infrastructure(
        db.clone(),
        ControlPlaneInfrastructure::new(clock.clone(), Arc::new(Ids)),
    );
    let storage = StorageRuntime::in_memory();
    let legacy_storage = StorageRuntime::in_memory();
    let blobs = owner
        .artifact_blob_generation_store_with_separate_storage(
            legacy_storage.clone(),
            storage.clone(),
        )
        .unwrap();
    let legacy = StorageArtifactBlobStore::new(legacy_storage.clone());
    let store = owner.installation();
    let policy = SeaOrmArtifactBlobRetentionPolicy::default();
    let payload = b"immutable generation GC fixture";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    legacy.put_verified(&digest, payload).await.unwrap();
    let first = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .unwrap();
    store
        .reserve_blob_publication(&first, clock.now())
        .await
        .unwrap();
    blobs.publish(&first).await.unwrap();
    store
        .release_blob_publication_reservation(&first)
        .await
        .unwrap();
    let old_key = Path::from(format!(
        "module-artifact/objects/platform/generations/{}",
        first.stage_id
    ));

    let marked = blobs.reconcile_generation_blobs(&policy).await.unwrap();
    assert_eq!(marked.newly_marked, 1);
    assert_eq!(
        blobs
            .reconcile_generation_blobs(&policy)
            .await
            .unwrap()
            .pending_grace,
        1
    );
    assert!(matches!(
        store
            .claim_unreferenced_blob_gc(&digest, clock.now())
            .await
            .unwrap(),
        ArtifactBlobGcClaimOutcome::Referenced { revoked: false }
    ));
    assert!(storage.objects.head(&old_key).await.is_ok());
    *clock.0.lock().unwrap() =
        fixed_time() + Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);
    let collected = blobs.reconcile_generation_blobs(&policy).await.unwrap();
    assert_eq!(collected.deleted, 1);
    assert!(matches!(
        storage.objects.head(&old_key).await,
        Err(object_store::Error::NotFound { .. })
    ));
    assert!(blobs.get_verified(&digest).await.is_err());
    assert_eq!(legacy.get_verified(&digest).await.unwrap(), payload);

    let second = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .unwrap();
    store
        .reserve_blob_publication(&second, clock.now())
        .await
        .unwrap();
    blobs.publish(&second).await.unwrap();
    store
        .release_blob_publication_reservation(&second)
        .await
        .unwrap();
    assert_ne!(first.stage_id, second.stage_id);
    // A worker which already dispatched the retired key can arrive after
    // republication. It never targets the current active generation.
    match storage.objects.delete(&old_key).await {
        Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
        Err(error) => panic!("unexpected storage error: {error}"),
    }
    assert!(!store.complete_blob_gc(&digest, 2).await.unwrap());
    assert_eq!(blobs.get_verified(&digest).await.unwrap(), payload);
    assert_eq!(
        blobs
            .reconcile_generation_blobs(&policy)
            .await
            .unwrap()
            .newly_marked,
        1
    );
    assert_eq!(
        blobs
            .reconcile_generation_blobs(&policy)
            .await
            .unwrap()
            .pending_grace,
        1
    );
    assert_eq!(blobs.get_verified(&digest).await.unwrap(), payload);
}

#[tokio::test]
async fn generation_gc_storage_failure_does_not_block_other_claims() {
    use rustok_modules::{
        ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure,
        SeaOrmArtifactBlobRetentionPolicy,
    };
    use std::sync::{Arc, Mutex};

    struct Clock(Mutex<DateTime<Utc>>);
    impl ControlPlaneClock for Clock {
        fn now(&self) -> DateTime<Utc> {
            *self.0.lock().unwrap()
        }
    }
    struct Ids;
    impl ControlPlaneIdGenerator for Ids {
        fn new_id(&self) -> Uuid {
            Uuid::new_v4()
        }
    }

    let db = setup_test_db().await;
    let clock = Arc::new(Clock(Mutex::new(fixed_time())));
    let owner = ModuleControlPlane::with_infrastructure(
        db.clone(),
        ControlPlaneInfrastructure::new(clock.clone(), Arc::new(Ids)),
    );
    let dir = tempfile::tempdir().unwrap();
    let storage = StorageRuntime::local(&rustok_storage::LocalStorageConfig {
        base_dir: dir.path().to_str().unwrap().into(),
        base_url: "/private".into(),
        fsync: false,
    })
    .unwrap();
    let blobs = owner.artifact_blob_generation_store(storage.clone());
    let store = owner.installation();
    let policy = SeaOrmArtifactBlobRetentionPolicy::default();
    let mut generations = Vec::new();
    for payload in [b"first fixture".as_slice(), b"second fixture".as_slice()] {
        let digest = format!(
            "sha256:{}",
            hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
        );
        let staged = blobs
            .stage(&digest, "application/octet-stream", payload)
            .await
            .unwrap();
        store
            .reserve_blob_publication(&staged, clock.now())
            .await
            .unwrap();
        blobs.publish(&staged).await.unwrap();
        store
            .release_blob_publication_reservation(&staged)
            .await
            .unwrap();
        let key = format!(
            "module-artifact/objects/platform/generations/{}",
            staged.stage_id
        );
        assert!(
            storage
                .objects
                .head(&Path::from(key.as_str()))
                .await
                .is_ok()
        );
        generations.push((digest, key));
    }

    // Inventory orders by digest. Force the first exact provider delete to
    // fail persistently; remove_file cannot delete a directory.
    generations.sort_unstable();
    let (failed_digest, failed_key) = &generations[0];
    let healthy_key = Path::from(generations[1].1.as_str());
    let blocked_path = dir.path().join(failed_key);
    assert_eq!(
        blobs
            .reconcile_generation_blobs(&policy)
            .await
            .unwrap()
            .newly_marked,
        2
    );
    std::fs::remove_file(&blocked_path).unwrap();
    std::fs::create_dir(&blocked_path).unwrap();
    *clock.0.lock().unwrap() =
        fixed_time() + Duration::seconds(ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS);

    for _ in 0..2 {
        assert!(matches!(
            blobs.reconcile_generation_blobs(&policy).await,
            Err(ModuleInstallationError::Blob(_))
        ));
        assert!(
            matches!(
                storage.objects.head(&healthy_key).await,
                Err(object_store::Error::NotFound { .. })
            ),
            "the first storage error must not strand the later generation"
        );
        let remaining = db
            .query_all_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT candidate.digest, candidate.state, generation.state AS generation_state
                 FROM module_artifact_blob_gc_candidates candidate
                 JOIN module_artifact_blob_generations generation
                   ON generation.generation_id=candidate.generation_id",
            ))
            .await
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            &remaining[0].try_get::<String>("", "digest").unwrap(),
            failed_digest
        );
        assert_eq!(
            remaining[0].try_get::<String>("", "state").unwrap(),
            "deleting"
        );
        assert_eq!(
            remaining[0]
                .try_get::<String>("", "generation_state")
                .unwrap(),
            "retired"
        );
    }

    // Repair only the disposable provider fault. The exact retired claim
    // must finish through NotFound plus the independent absence read.
    std::fs::remove_dir(blocked_path).unwrap();
    let recovered = blobs.reconcile_generation_blobs(&policy).await.unwrap();
    assert_eq!(recovered.deleted, 1);
    assert_eq!(
        blobs
            .reconcile_generation_blobs(&policy)
            .await
            .unwrap()
            .scanned,
        0
    );
}

#[tokio::test]
async fn legacy_copy_receipt_is_nonserving_and_replay_rehashes_both_objects() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let storage = StorageRuntime::in_memory();
    let legacy = owner.artifact_blob_store(storage.clone());
    let generation = owner.artifact_blob_generation_store(storage.clone());
    let payload = b"legacy CAS cutover payload";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    let legacy_key = Path::from(format!(
        "module-artifact/objects/platform/sha256/{}/{}/{}",
        &digest[7..9],
        &digest[9..11],
        &digest[7..],
    ));
    assert!(
        generation
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err()
    );
    legacy.put_verified(&digest, payload).await.unwrap();
    assert!(
        legacy
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err()
    );
    let receipt = generation
        .prepare_legacy_blob_generation(&digest)
        .await
        .unwrap();
    assert_eq!(receipt.digest, digest);
    assert_eq!(receipt.size_bytes, payload.len() as u64);
    let key = Path::from(format!(
        "module-artifact/objects/platform/generations/{}",
        receipt.generation_id
    ));
    assert_eq!(
        storage
            .objects
            .get(&key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        payload
    );
    assert_eq!(legacy.get_verified(&digest).await.unwrap(), payload);
    assert!(
        generation.get_verified(&digest).await.is_err(),
        "preparation is not active publication"
    );
    assert_eq!(
        generation
            .reconcile_generation_blobs(
                &rustok_modules::SeaOrmArtifactBlobRetentionPolicy::default(),
            )
            .await
            .unwrap()
            .scanned,
        0,
        "preparation is not GC inventory"
    );

    let reopened =
        ModuleControlPlane::new(db.clone()).artifact_blob_generation_store(storage.clone());
    assert_eq!(
        reopened
            .prepare_legacy_blob_generation(&digest)
            .await
            .unwrap(),
        receipt
    );
    for sql in [
        "UPDATE module_artifact_blob_generations SET state='published' WHERE generation_id=?1",
        "UPDATE module_artifact_blob_cutover_copies SET verified_at=NULL WHERE generation_id=?1",
        "UPDATE module_artifact_blob_cutover_copies SET size_bytes=size_bytes+1 WHERE generation_id=?1",
        "DELETE FROM module_artifact_blob_cutover_copies WHERE generation_id=?1",
        "INSERT OR REPLACE INTO module_artifact_blob_cutover_copies
         SELECT generation_id,digest,size_bytes,reserved_at,NULL
         FROM module_artifact_blob_cutover_copies WHERE generation_id=?1",
    ] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                sql,
                vec![receipt.generation_id.to_string().into()],
            ))
            .await
            .is_err(),
            "must reject {sql}"
        );
    }
    storage
        .objects
        .put(&legacy_key, b"wrong source".to_vec().into())
        .await
        .unwrap();
    assert!(
        reopened
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err(),
        "source replay must rehash"
    );
    storage
        .objects
        .put(&legacy_key, payload.to_vec().into())
        .await
        .unwrap();
    storage
        .objects
        .put(&key, b"wrong target".to_vec().into())
        .await
        .unwrap();
    assert!(
        reopened
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err(),
        "receipt cannot hide target corruption"
    );
    storage.objects.delete(&key).await.unwrap();
    assert!(
        reopened
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err(),
        "missing selected allocation cannot be recreated"
    );
    assert!(storage.objects.head(&key).await.is_err());
    assert_eq!(legacy.get_verified(&digest).await.unwrap(), payload);
}

#[tokio::test]
async fn failed_legacy_copy_never_reuses_its_key_or_turns_collision_into_receipt() {
    use rustok_modules::{ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure};
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    struct Clock;
    impl ControlPlaneClock for Clock {
        fn now(&self) -> DateTime<Utc> {
            fixed_time()
        }
    }
    struct Ids(Mutex<VecDeque<Uuid>>);
    impl ControlPlaneIdGenerator for Ids {
        fn new_id(&self) -> Uuid {
            self.0.lock().unwrap().pop_front().unwrap()
        }
    }

    let db = setup_test_db().await;
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let owner = ModuleControlPlane::with_infrastructure(
        db.clone(),
        ControlPlaneInfrastructure::new(
            Arc::new(Clock),
            Arc::new(Ids(Mutex::new(VecDeque::from([first, first, second])))),
        ),
    );
    let storage = StorageRuntime::in_memory();
    // Independent legacy composition: the injected IDs below belong to
    // generation copy attempts, not the new legacy external-effect receipts.
    let legacy = ModuleControlPlane::new(db.clone()).artifact_blob_store(storage.clone());
    let generation = owner.artifact_blob_generation_store(storage.clone());
    let payload = b"legacy collision fixture";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    legacy.put_verified(&digest, payload).await.unwrap();
    let first_key = Path::from(format!(
        "module-artifact/objects/platform/generations/{first}"
    ));
    storage
        .objects
        .put(&first_key, payload.to_vec().into())
        .await
        .unwrap();
    assert!(
        generation
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err(),
        "matching bytes do not prove create ownership"
    );
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT verified_at FROM module_artifact_blob_cutover_copies WHERE generation_id=?1",
            vec![first.to_string().into()],
        ))
        .await
        .unwrap()
        .expect("failed attempt is durable");
    assert_eq!(
        row.try_get::<Option<String>>("", "verified_at").unwrap(),
        None
    );
    storage.objects.delete(&first_key).await.unwrap();
    assert!(
        generation
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err(),
        "allocated key cannot be retried"
    );
    assert!(storage.objects.head(&first_key).await.is_err());
    let receipt = generation
        .prepare_legacy_blob_generation(&digest)
        .await
        .unwrap();
    assert_eq!(receipt.generation_id, second);
    assert_eq!(receipt.size_bytes, payload.len() as u64);
    // The generator has no remaining IDs; exact replay must not allocate.
    assert_eq!(
        generation
            .prepare_legacy_blob_generation(&digest)
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(legacy.get_verified(&digest).await.unwrap(), payload);
    assert!(generation.get_verified(&digest).await.is_err());
}

#[tokio::test]
async fn legacy_copy_does_not_infer_safety_from_an_expired_delete_claim() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db);
    let storage = StorageRuntime::in_memory();
    let legacy = owner.artifact_blob_store(storage.clone());
    let generation = owner.artifact_blob_generation_store(storage);
    let payload = b"legacy deleting claim fixture";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    legacy.put_verified(&digest, payload).await.unwrap();
    let store = owner.installation();
    let old = fixed_time() - Duration::days(1);
    store
        .mark_unreferenced_blob(&digest, old, old)
        .await
        .unwrap();
    assert!(matches!(
        store
            .claim_unreferenced_blob_gc(&digest, old)
            .await
            .unwrap(),
        ArtifactBlobGcClaimOutcome::Claimed(_)
    ));
    assert!(
        generation
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err()
    );
    assert_eq!(legacy.get_verified(&digest).await.unwrap(), payload);
}

#[tokio::test]
async fn storage_cutover_drain_is_monotonic_and_blocks_new_durable_admissions() {
    use rustok_modules::ArtifactStorageCutoverPhase;

    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let cutover = owner.artifact_storage_cutover();
    let store = owner.installation();
    let old = fixed_time() - Duration::days(2);
    let digest = format!("sha256:{}", "a".repeat(64));
    let reservation_digest = format!("sha256:{}", "b".repeat(64));
    let next_digest = format!("sha256:{}", "c".repeat(64));
    let next_reservation_digest = format!("sha256:{}", "d".repeat(64));
    let old_reservation = StagedArtifactBlob {
        stage_id: Uuid::new_v4(),
        digest: reservation_digest,
        media_type: "application/octet-stream".into(),
        size_bytes: 1,
        staging_object_key: None,
    };
    store
        .reserve_blob_publication(&old_reservation, old)
        .await
        .unwrap();
    store
        .mark_unreferenced_blob(&digest, old, old)
        .await
        .unwrap();
    let claim = match store
        .claim_unreferenced_blob_gc(&digest, old)
        .await
        .unwrap()
    {
        ArtifactBlobGcClaimOutcome::Claimed(candidate) => candidate,
        other => panic!("expected claim, got {other:?}"),
    };
    let initial = cutover.status().await.unwrap();
    assert_eq!(initial.phase, ArtifactStorageCutoverPhase::Legacy);
    assert_eq!(initial.revision, 0);
    assert_eq!(
        initial.publication_reservations, 1,
        "expired persisted rows still count"
    );
    assert_eq!(initial.deleting_gc_candidates, 1);
    let drain_id = Uuid::new_v4();
    assert!(cutover.begin_drain(Uuid::nil()).await.is_err());
    assert!(cutover.confirm_database_drained(drain_id).await.is_err());
    let draining = cutover.begin_drain(drain_id).await.unwrap();
    assert_eq!(draining.phase, ArtifactStorageCutoverPhase::Draining);
    assert_eq!(draining.revision, 1);
    assert_eq!(draining.drain_id, Some(drain_id));
    assert!(draining.has_outstanding_admissions());
    let reopened = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
    assert_eq!(reopened.begin_drain(drain_id).await.unwrap(), draining);
    assert!(reopened.begin_drain(Uuid::new_v4()).await.is_err());
    assert!(reopened.confirm_database_drained(drain_id).await.is_err());

    let new_reservation = StagedArtifactBlob {
        stage_id: Uuid::new_v4(),
        digest: next_reservation_digest,
        ..old_reservation.clone()
    };
    assert!(
        store
            .reserve_blob_publication(&new_reservation, Utc::now())
            .await
            .is_err()
    );
    store
        .mark_unreferenced_blob(&next_digest, old, old)
        .await
        .unwrap();
    assert!(
        store
            .claim_unreferenced_blob_gc(&next_digest, Utc::now())
            .await
            .is_err()
    );
    assert!(
        matches!(
            store
                .claim_unreferenced_blob_gc(&digest, Utc::now())
                .await
                .unwrap(),
            ArtifactBlobGcClaimOutcome::ClaimInProgress(_)
        ),
        "legacy timeout is not settlement"
    );

    // Raw DML cannot invent a new binding or skip the SQL drain check.
    let claim_id = Uuid::new_v4();
    assert!(db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO module_artifact_node_claim_payloads
         (claim_id,reconciliation_id,node_id,installation_id,release_digest,payload_digest,generation_id)
         VALUES (?1,?2,?3,?4,?5,?5,NULL)",
        vec![claim_id.to_string().into(), Uuid::new_v4().to_string().into(),
             Uuid::new_v4().to_string().into(), Uuid::new_v4().to_string().into(),
             digest.clone().into()],
    )).await.is_err());
    assert!(
        db.execute_unprepared(
            "UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,
         database_drained_at=drain_started_at WHERE state_id='current'",
        )
        .await
        .is_err()
    );
    assert!(
        store
            .complete_blob_gc(&digest, claim.revision)
            .await
            .unwrap()
    );
    assert!(
        reopened.confirm_database_drained(drain_id).await.is_err(),
        "reservation is still outstanding"
    );
    // A routine GC observation is not explicit settlement of an expired
    // reservation during the drain.
    store
        .mark_unreferenced_blob(
            &old_reservation.digest,
            Utc::now(),
            Utc::now() + Duration::hours(24),
        )
        .await
        .unwrap();
    assert_eq!(reopened.status().await.unwrap().publication_reservations, 1);
    assert!(reopened.confirm_database_drained(drain_id).await.is_err());
    assert!(
        store
            .release_blob_publication_reservation(&old_reservation)
            .await
            .unwrap()
    );
    let confirmed = reopened.confirm_database_drained(drain_id).await.unwrap();
    assert_eq!(
        confirmed.phase,
        ArtifactStorageCutoverPhase::DatabaseDrained
    );
    assert_eq!(confirmed.revision, 2);
    assert_eq!(confirmed.drain_started_at, draining.drain_started_at);
    assert!(confirmed.database_drained_at.is_some());
    assert!(!confirmed.has_outstanding_admissions());
    assert_eq!(
        reopened.confirm_database_drained(drain_id).await.unwrap(),
        confirmed
    );
    assert_eq!(reopened.begin_drain(drain_id).await.unwrap(), confirmed);
    assert!(
        reopened
            .confirm_database_drained(Uuid::new_v4())
            .await
            .is_err()
    );
    assert!(
        store
            .reserve_blob_publication(&new_reservation, Utc::now())
            .await
            .is_err()
    );
    assert!(
        store
            .claim_unreferenced_blob_gc(&next_digest, Utc::now())
            .await
            .is_err()
    );
    for sql in [
        "DELETE FROM module_artifact_storage_cutover",
        "INSERT OR REPLACE INTO module_artifact_storage_cutover(state_id,phase,revision)
         VALUES ('current','legacy',0)",
        "UPDATE module_artifact_storage_cutover SET phase='legacy',revision=0,
         drain_id=NULL,drain_started_at=NULL,database_drained_at=NULL",
        "UPDATE module_artifact_storage_cutover SET phase='generation_active',revision=3",
        "UPDATE module_artifact_storage_cutover SET revision=revision+1",
    ] {
        assert!(
            db.execute_unprepared(sql).await.is_err(),
            "must reject {sql}"
        );
    }
    assert_eq!(reopened.status().await.unwrap(), confirmed);
}

#[tokio::test]
async fn owner_legacy_effects_register_exact_keys_and_stop_dispatch_after_drain() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let storage = StorageRuntime::in_memory();
    let blobs = owner.artifact_blob_store(storage.clone());
    let cutover = owner.artifact_storage_cutover();
    let payload = b"legacy effect journal fixture";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    let key = format!(
        "module-artifact/objects/platform/sha256/{}/{}/{}",
        &digest[7..9],
        &digest[9..11],
        &digest[7..]
    );
    blobs.put_verified(&digest, payload).await.unwrap();
    owner
        .clone()
        .artifact_blob_store(storage.clone())
        .put_verified(&digest, payload)
        .await
        .unwrap();
    let rows = db.query_all_raw(Statement::from_string(db.get_database_backend(),
        "SELECT kind,digest,storage_key,admission_revision,returned_at,outcome,worker_instance_id
         FROM module_artifact_legacy_cas_effects ORDER BY outcome")).await.unwrap();
    assert_eq!(rows.len(), 2);
    let worker_id = rows[0].try_get::<String>("", "worker_instance_id").unwrap();
    assert!(!Uuid::parse_str(&worker_id).unwrap().is_nil());
    for row in &rows {
        assert_eq!(
            row.try_get::<String>("", "worker_instance_id").unwrap(),
            worker_id
        );
        assert_eq!(row.try_get::<String>("", "kind").unwrap(), "put");
        assert_eq!(row.try_get::<String>("", "digest").unwrap(), digest);
        assert_eq!(row.try_get::<String>("", "storage_key").unwrap(), key);
        assert_eq!(row.try_get::<i64>("", "admission_revision").unwrap(), 0);
        assert!(
            row.try_get::<Option<String>>("", "returned_at")
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            row.try_get::<String>("", "outcome").unwrap().as_str(),
            "success" | "already_exists" | "precondition"
        ));
    }
    assert_eq!(cutover.status().await.unwrap().unresolved_legacy_effects, 0);
    blobs.delete(&digest).await.unwrap();
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_err()
    );
    blobs.put_verified(&digest, payload).await.unwrap();

    let staged = blobs
        .stage(&digest, "application/octet-stream", payload)
        .await
        .unwrap();
    let reader = StorageArtifactBlobStore::for_assignment_reads(storage.clone());
    assert_eq!(reader.get_verified(&digest).await.unwrap(), payload);
    assert!(reader.put_verified(&digest, payload).await.is_err());
    assert!(
        reader
            .stage(&digest, "application/octet-stream", payload)
            .await
            .is_err()
    );
    assert!(reader.publish(&staged).await.is_err());
    assert!(reader.discard(&staged).await.is_err());
    assert!(reader.delete(&digest).await.is_err());

    let second_owner = ModuleControlPlane::new(db.clone());
    second_owner
        .artifact_blob_store(storage.clone())
        .put_verified(&digest, payload)
        .await
        .unwrap();
    let workers = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT worker_instance_id FROM module_artifact_legacy_cas_workers",
        ))
        .await
        .unwrap();
    assert_eq!(
        workers.len(),
        2,
        "independent owner compositions have distinct worker identities"
    );
    assert!(
        workers
            .iter()
            .any(|row| row.try_get::<String>("", "worker_instance_id").unwrap() != worker_id)
    );
    let drain_id = Uuid::new_v4();
    cutover.begin_drain(drain_id).await.unwrap();
    let other_payload = b"not admitted after drain";
    let other_digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(other_payload))
    );
    assert!(
        blobs
            .put_verified(&other_digest, other_payload)
            .await
            .is_err()
    );
    assert!(
        second_owner
            .artifact_blob_store(storage.clone())
            .put_verified(&other_digest, other_payload)
            .await
            .is_err()
    );
    assert!(
        ModuleControlPlane::new(db.clone())
            .artifact_blob_store(storage.clone())
            .put_verified(&other_digest, other_payload)
            .await
            .is_err()
    );
    let workers_after = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT worker_instance_id FROM module_artifact_legacy_cas_workers",
        ))
        .await
        .unwrap();
    assert_eq!(
        workers_after.len(),
        2,
        "drain prevents registration of new workers"
    );
    assert!(blobs.publish(&staged).await.is_err());
    assert!(blobs.delete(&digest).await.is_err());
    assert!(blobs.get_verified(&other_digest).await.is_err());
    assert_eq!(blobs.get_verified(&digest).await.unwrap(), payload);
    // Staging is a separate namespace and this cleanup is still allowed.
    blobs.discard(&staged).await.unwrap();
    let all = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT kind,outcome FROM module_artifact_legacy_cas_effects",
        ))
        .await
        .unwrap();
    assert_eq!(
        all.len(),
        5,
        "blocked operations never register or dispatch a new effect"
    );
    assert_eq!(
        all.iter()
            .filter(|row| row.try_get::<String>("", "kind").unwrap() == "delete")
            .count(),
        1
    );
    assert_eq!(
        cutover
            .confirm_database_drained(drain_id)
            .await
            .unwrap()
            .unresolved_legacy_effects,
        0
    );
}

#[tokio::test]
async fn legacy_gc_storage_failure_allows_progress_without_replaying_delete() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let store = owner.installation();
    let dir = tempfile::tempdir().unwrap();
    let storage = StorageRuntime::local(&rustok_storage::LocalStorageConfig {
        base_dir: dir.path().to_str().unwrap().into(),
        base_url: "/private".into(),
        fsync: false,
    })
    .unwrap();
    let failed = format!("sha256:{}", "0".repeat(64));
    let payload = b"independent legacy GC object";
    let healthy = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    let key = |digest: &str| {
        format!(
            "module-artifact/objects/platform/sha256/{}/{}/{}",
            &digest[7..9],
            &digest[9..11],
            &digest[7..]
        )
    };
    assert!(failed < healthy, "the failed claim must sort first");
    // Make DELETE fail for one exact key without breaking its neighbors;
    // a directory is not a published object in the local storage listing.
    std::fs::create_dir_all(dir.path().join(key(&failed))).unwrap();
    owner
        .artifact_blob_store(storage.clone())
        .put_verified(&healthy, payload)
        .await
        .unwrap();
    let now = Utc::now();
    for digest in [&failed, &healthy] {
        assert!(matches!(
            store
                .mark_unreferenced_blob(digest, now - Duration::days(2), now - Duration::days(1))
                .await
                .unwrap(),
            ArtifactBlobGcMarkOutcome::Marked(_)
        ));
    }
    let reconciler = owner.artifact_blob_reconciler(storage.clone());
    let policy = owner.artifact_blob_retention_policy().await.unwrap();

    assert!(matches!(
        reconciler.reconcile_published_blobs(&policy).await,
        Err(ModuleInstallationError::BlobCollectionUnconfirmed {
            operation: "delete",
            ..
        })
    ));
    assert!(
        matches!(
            storage.objects.head(&Path::from(key(&healthy))).await,
            Err(object_store::Error::NotFound { .. })
        ),
        "the first storage error must not strand the other legacy claim"
    );

    let next = owner
        .artifact_blob_reconciler(storage)
        .reconcile_published_blobs(&policy)
        .await
        .unwrap();
    assert_eq!(next.claim_in_progress, 1);
    assert_eq!(next.deleted, 0);
    let remaining = store.blob_gc_candidates().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].digest, failed);
    assert_eq!(remaining[0].state, ArtifactBlobGcCandidateState::Deleting);
    let effects = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT digest, outcome FROM module_artifact_legacy_cas_effects
         WHERE kind='delete' ORDER BY digest",
        ))
        .await
        .unwrap();
    assert_eq!(effects.len(), 2, "exactly one DELETE per claim");
    assert_eq!(effects[0].try_get::<String>("", "digest").unwrap(), failed);
    assert_eq!(
        effects[0].try_get::<Option<String>>("", "outcome").unwrap(),
        None
    );
    assert_eq!(effects[1].try_get::<String>("", "digest").unwrap(), healthy);
    assert_eq!(
        effects[1].try_get::<String>("", "outcome").unwrap(),
        "success"
    );
}

#[tokio::test]
async fn legacy_gc_stops_after_two_unconfirmed_provider_effects() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let store = owner.installation();
    let dir = tempfile::tempdir().unwrap();
    let storage = StorageRuntime::local(&rustok_storage::LocalStorageConfig {
        base_dir: dir.path().to_str().unwrap().into(),
        base_url: "/private".into(),
        fsync: false,
    })
    .unwrap();
    let now = Utc::now();
    for shard in ['a', 'b', 'c'] {
        let hash = shard.to_string().repeat(64);
        let digest = format!("sha256:{hash}");
        if shard != 'c' {
            let path = format!(
                "module-artifact/objects/platform/sha256/{}/{}/{hash}",
                &hash[..2],
                &hash[2..4]
            );
            std::fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        assert!(matches!(
            store
                .mark_unreferenced_blob(&digest, now - Duration::days(2), now - Duration::days(1))
                .await
                .unwrap(),
            ArtifactBlobGcMarkOutcome::Marked(_)
        ));
    }
    let policy = owner.artifact_blob_retention_policy().await.unwrap();
    let reconciler = owner.artifact_blob_reconciler(storage);
    assert!(reconciler.reconcile_published_blobs(&policy).await.is_err());
    let remaining = store.blob_gc_candidates().await.unwrap();
    assert_eq!(
        remaining
            .iter()
            .map(|candidate| candidate.state)
            .collect::<Vec<_>>(),
        [
            ArtifactBlobGcCandidateState::Deleting,
            ArtifactBlobGcCandidateState::Deleting,
            ArtifactBlobGcCandidateState::Marked,
        ],
        "a provider outage must not acquire more destructive claims this pass"
    );
    let next = reconciler.reconcile_published_blobs(&policy).await.unwrap();
    assert_eq!(next.claim_in_progress, 2);
    assert_eq!(next.deleted, 1, "the untouched claim progresses next pass");
    assert_eq!(
        owner
            .artifact_storage_cutover()
            .status()
            .await
            .unwrap()
            .unresolved_legacy_effects,
        2
    );
}

#[tokio::test]
async fn legacy_gc_journal_failure_stops_before_other_deletes() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let store = owner.installation();
    let first = format!("sha256:{}", "a".repeat(64));
    let later = format!("sha256:{}", "b".repeat(64));
    let now = Utc::now();
    for digest in [&first, &later] {
        assert!(matches!(
            store
                .mark_unreferenced_blob(digest, now - Duration::days(2), now - Duration::days(1))
                .await
                .unwrap(),
            ArtifactBlobGcMarkOutcome::Marked(_)
        ));
    }
    // Both keys are absent, so a terminal DELETE must attempt to settle
    // its journal receipt. Inject a DB failure at that exact boundary.
    db.execute_unprepared(
        "CREATE TRIGGER test_fail_delete_receipt
         BEFORE UPDATE OF returned_at ON module_artifact_legacy_cas_effects
         WHEN OLD.kind='delete'
         BEGIN SELECT RAISE(ABORT, 'injected terminal receipt failure'); END",
    )
    .await
    .unwrap();
    let reconciler = owner.artifact_blob_reconciler(StorageRuntime::in_memory());
    let policy = owner.artifact_blob_retention_policy().await.unwrap();
    assert!(matches!(
        reconciler.reconcile_published_blobs(&policy).await,
        Err(ModuleInstallationError::Store(message)) if message.contains("injected terminal receipt failure")
    ));
    let remaining = store.blob_gc_candidates().await.unwrap();
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[0].digest, first);
    assert_eq!(remaining[0].state, ArtifactBlobGcCandidateState::Deleting);
    assert_eq!(remaining[1].digest, later);
    assert_eq!(remaining[1].state, ArtifactBlobGcCandidateState::Marked);
    assert_eq!(
        owner
            .artifact_storage_cutover()
            .status()
            .await
            .unwrap()
            .unresolved_legacy_effects,
        1
    );
}

#[tokio::test]
async fn legacy_gc_completes_not_found_only_after_logical_absence() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let store = owner.installation();
    let dir = tempfile::tempdir().unwrap();
    let storage = StorageRuntime::local(&rustok_storage::LocalStorageConfig {
        base_dir: dir.path().to_str().unwrap().into(),
        base_url: "/private".into(),
        fsync: false,
    })
    .unwrap();
    let digest = format!("sha256:{}", "a".repeat(64));
    let now = Utc::now();
    assert!(matches!(
        store
            .mark_unreferenced_blob(&digest, now - Duration::days(2), now - Duration::days(1))
            .await
            .unwrap(),
        ArtifactBlobGcMarkOutcome::Marked(_)
    ));

    let reconciler = owner.artifact_blob_reconciler(storage);
    let policy = owner.artifact_blob_retention_policy().await.unwrap();
    let report = reconciler.reconcile_published_blobs(&policy).await.unwrap();
    assert_eq!(report.deleted, 1, "an absent key completes the exact claim");
    assert!(store.blob_gc_candidates().await.unwrap().is_empty());
    assert_eq!(
        reconciler
            .reconcile_published_blobs(&policy)
            .await
            .unwrap()
            .scanned,
        0
    );

    let effects = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT kind,digest,outcome,returned_at FROM module_artifact_legacy_cas_effects",
        ))
        .await
        .unwrap();
    assert_eq!(effects.len(), 1, "no repeat delete was issued");
    let effect = &effects[0];
    assert_eq!(effect.try_get::<String>("", "kind").unwrap(), "delete");
    assert_eq!(effect.try_get::<String>("", "digest").unwrap(), digest);
    assert_eq!(
        effect.try_get::<String>("", "outcome").unwrap(),
        "not_found"
    );
    assert!(
        effect
            .try_get::<Option<String>>("", "returned_at")
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn unresolved_legacy_effect_blocks_drain_and_cannot_be_reset_or_replaced() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let cutover = owner.artifact_storage_cutover();
    let digest = format!("sha256:{}", "a".repeat(64));
    let key = format!(
        "module-artifact/objects/platform/sha256/aa/aa/{}",
        &digest[7..]
    );
    let effect = Uuid::new_v4();
    let worker = Uuid::new_v4();
    let started = "2026-10-25T12:00:00.000+00:00";
    db.execute_raw(Statement::from_sql_and_values(db.get_database_backend(),
        "INSERT INTO module_artifact_legacy_cas_workers (worker_instance_id,admission_revision,registered_at) VALUES (?1,0,?2)",
        vec![worker.to_string().into(), started.into()],
    )).await.unwrap();
    for sql in [
        "UPDATE module_artifact_legacy_cas_workers SET admission_revision=1",
        "DELETE FROM module_artifact_legacy_cas_workers",
        "INSERT OR REPLACE INTO module_artifact_legacy_cas_workers SELECT * FROM module_artifact_legacy_cas_workers",
    ] {
        assert!(
            db.execute_unprepared(sql).await.is_err(),
            "must reject {sql}"
        );
    }
    for invalid_worker in [None, Some(Uuid::new_v4().to_string())] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                "INSERT INTO module_artifact_legacy_cas_effects
             (effect_id,kind,digest,storage_key,admission_revision,started_at,worker_instance_id)
             VALUES (?1,'put',?2,?3,0,?4,?5)",
                vec![
                    effect.to_string().into(),
                    digest.clone().into(),
                    key.clone().into(),
                    started.into(),
                    invalid_worker.into()
                ],
            ))
            .await
            .is_err()
        );
    }
    // Simulate process death after committed dispatch permission, before
    // observing a terminal provider response. No lease can retire it.
    db.execute_raw(Statement::from_sql_and_values(db.get_database_backend(),
        "INSERT INTO module_artifact_legacy_cas_effects
         (effect_id,kind,digest,storage_key,admission_revision,started_at,worker_instance_id,returned_at,outcome)
         VALUES (?1,'put',?2,?3,0,?4,?5,NULL,NULL)",
        vec![effect.to_string().into(), digest.clone().into(), key.clone().into(), started.into(), worker.to_string().into()],
    )).await.unwrap();
    let drain_id = Uuid::new_v4();
    let status = cutover.begin_drain(drain_id).await.unwrap();
    assert_eq!(status.unresolved_legacy_effects, 1);
    assert!(status.has_outstanding_admissions());
    assert_eq!(status.publication_reservations, 0);
    assert_eq!(status.deleting_gc_candidates, 0);
    assert_eq!(status.active_node_claims, 0);
    let reopened = ModuleControlPlane::new(db.clone()).artifact_storage_cutover();
    assert!(reopened.confirm_database_drained(drain_id).await.is_err());
    for sql in [
        "UPDATE module_artifact_storage_cutover SET phase='database_drained',revision=2,database_drained_at=drain_started_at",
        "DELETE FROM module_artifact_legacy_cas_effects",
        "UPDATE module_artifact_legacy_cas_effects SET kind='delete'",
        "UPDATE module_artifact_legacy_cas_effects SET worker_instance_id=NULL,returned_at=started_at,outcome='success'",
        "UPDATE module_artifact_legacy_cas_effects SET outcome='success'",
        "UPDATE module_artifact_legacy_cas_effects SET returned_at=started_at,outcome='not_found'",
        "INSERT OR REPLACE INTO module_artifact_legacy_cas_effects
         (effect_id,kind,digest,storage_key,admission_revision,started_at,returned_at,outcome,worker_instance_id)
         SELECT effect_id,kind,digest,storage_key,admission_revision,started_at,NULL,NULL,worker_instance_id
         FROM module_artifact_legacy_cas_effects",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "must reject {sql}");
    }
    assert_eq!(
        reopened.status().await.unwrap().unresolved_legacy_effects,
        1
    );
    // Fixture-only exact return evidence; production requires the original
    // adapter permit or a future explicit external reconciliation command.
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE module_artifact_legacy_cas_effects SET returned_at=started_at,outcome='success'
         WHERE effect_id=?1",
        vec![effect.to_string().into()],
    ))
    .await
    .unwrap();
    let drained = reopened.confirm_database_drained(drain_id).await.unwrap();
    assert_eq!(drained.unresolved_legacy_effects, 0);
    assert!(
        db.execute_unprepared(
            "UPDATE module_artifact_legacy_cas_effects SET returned_at=NULL,outcome=NULL"
        )
        .await
        .is_err()
    );
    assert!(
        db.execute_unprepared("DELETE FROM module_artifact_legacy_cas_effects")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn duplicate_legacy_effect_identity_fails_before_storage_dispatch() {
    use rustok_modules::{ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure};
    use std::sync::Arc;
    struct Clock;
    impl ControlPlaneClock for Clock {
        fn now(&self) -> DateTime<Utc> {
            fixed_time()
        }
    }
    struct Id(Uuid);
    impl ControlPlaneIdGenerator for Id {
        fn new_id(&self) -> Uuid {
            self.0
        }
    }

    let db = setup_test_db().await;
    let infrastructure =
        ControlPlaneInfrastructure::new(Arc::new(Clock), Arc::new(Id(Uuid::new_v4())));
    let owner = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure.clone());
    let storage = StorageRuntime::in_memory();
    let blobs = owner.artifact_blob_store(storage);
    let first = b"first effect";
    let second = b"duplicate effect identity";
    let first_digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(first))
    );
    let second_digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(second))
    );
    blobs.put_verified(&first_digest, first).await.unwrap();
    assert!(blobs.put_verified(&second_digest, second).await.is_err());
    assert!(blobs.get_verified(&second_digest).await.is_err());
    let duplicate_worker = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure);
    assert!(
        duplicate_worker
            .artifact_blob_store(StorageRuntime::in_memory())
            .put_verified(&second_digest, second)
            .await
            .is_err()
    );
    assert!(blobs.delete(&first_digest).await.is_err());
    assert_eq!(blobs.get_verified(&first_digest).await.unwrap(), first);
    assert_eq!(
        owner
            .artifact_storage_cutover()
            .status()
            .await
            .unwrap()
            .unresolved_legacy_effects,
        0
    );
}

#[tokio::test]
async fn separate_generation_storage_never_falls_back_to_legacy_client() {
    let db = setup_test_db().await;
    let owner = ModuleControlPlane::new(db.clone());
    let legacy_storage = StorageRuntime::in_memory();
    let generation_storage = StorageRuntime::in_memory();
    assert!(
        owner
            .artifact_blob_generation_store_with_separate_storage(
                legacy_storage.clone(),
                legacy_storage.clone(),
            )
            .is_err()
    );
    let legacy = owner.artifact_blob_store(legacy_storage.clone());
    let generation = owner
        .artifact_blob_generation_store_with_separate_storage(
            legacy_storage.clone(),
            generation_storage.clone(),
        )
        .unwrap();
    let payload = b"separate credential generation fixture";
    let digest = format!(
        "sha256:{}",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(payload))
    );
    legacy.put_verified(&digest, payload).await.unwrap();
    let receipt = generation
        .prepare_legacy_blob_generation(&digest)
        .await
        .unwrap();
    let generation_key = Path::from(format!(
        "module-artifact/objects/platform/generations/{}",
        receipt.generation_id
    ));
    let legacy_key = Path::from(format!(
        "module-artifact/objects/platform/sha256/{}/{}/{}",
        &digest[7..9],
        &digest[9..11],
        &digest[7..],
    ));
    assert!(legacy_storage.objects.head(&generation_key).await.is_err());
    assert!(generation_storage.objects.head(&legacy_key).await.is_err());
    assert_eq!(
        generation_storage
            .objects
            .get(&generation_key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        payload
    );
    generation_storage
        .objects
        .delete(&generation_key)
        .await
        .unwrap();
    legacy_storage
        .objects
        .put(&generation_key, payload.to_vec().into())
        .await
        .unwrap();
    assert!(
        generation
            .prepare_legacy_blob_generation(&digest)
            .await
            .is_err()
    );
    assert_eq!(legacy.get_verified(&digest).await.unwrap(), payload);
    assert!(
        generation_storage
            .objects
            .head(&generation_key)
            .await
            .is_err()
    );
}
