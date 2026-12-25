//! Object upload, delete, revisioning, quota, and continuation tests.
#![allow(unused_imports)]

use super::super::*;
use super::fixtures::*;

#[test]
fn sandbox_object_data_adapter_accepts_only_bounded_base64_payloads() {
    let mut call = CapabilityCall {
        execution_id: Uuid::new_v4(),
        subject: SandboxSubject::ModuleArtifact {
            installation_id: Uuid::new_v4(),
            slug: "sample_module".to_string(),
            version: "1.0.0".to_string(),
            digest: "sha256:sample".to_string(),
        },
        context: CapabilityCallContext {
            phase: ExecutionPhase::Manual,
            tenant_id: Some(Uuid::new_v4()),
            actor_id: None,
            trace_id: None,
            idempotency_key: None,
        },
        capability: CapabilityName::new("platform.data.objects").expect("capability name"),
        operation: "put".to_string(),
        input: json!({
            "name": "exports/report.json",
            "content_type": "application/json",
            "data_base64": "e30=",
            "idempotency_key": Uuid::new_v4(),
        }),
    };
    assert!(matches!(
        decode_object_data_capability_call(&call),
        Ok(ObjectDataCapabilityCall::Put { .. })
    ));

    call.input = json!({
        "name": "exports/report.json",
        "content_type": "application/json",
        "data_base64": "not-base64",
        "idempotency_key": Uuid::new_v4(),
    });
    assert!(decode_object_data_capability_call(&call).is_err());
}

#[test]
fn sandbox_object_delete_requires_revision_and_idempotency() {
    let mut call = CapabilityCall {
        execution_id: Uuid::new_v4(),
        subject: SandboxSubject::ModuleArtifact {
            installation_id: Uuid::new_v4(),
            slug: "sample_module".to_string(),
            version: "1.0.0".to_string(),
            digest: "sha256:sample".to_string(),
        },
        context: CapabilityCallContext {
            phase: ExecutionPhase::Manual,
            tenant_id: Some(Uuid::new_v4()),
            actor_id: None,
            trace_id: None,
            idempotency_key: None,
        },
        capability: CapabilityName::new("platform.data.objects").expect("capability name"),
        operation: "delete".to_string(),
        input: json!({
            "name": "exports/report.json",
            "expected_revision": 4,
            "idempotency_key": Uuid::new_v4(),
        }),
    };
    let decoded = decode_object_data_capability_call(&call).expect("delete request");
    assert!(matches!(
        decoded,
        ObjectDataCapabilityCall::Delete {
            request: ArtifactDataObjectDeleteRequest {
                expected_revision: 4,
                ..
            }
        }
    ));

    call.input["expected_revision"] = json!(0);
    assert!(decode_object_data_capability_call(&call).is_err());
    call.input["expected_revision"] = json!(4);
    call.input["idempotency_key"] = json!("not-a-uuid");
    assert!(decode_object_data_capability_call(&call).is_err());
}

struct CollisionClock(chrono::DateTime<chrono::Utc>);

impl crate::ControlPlaneClock for CollisionClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.0
    }
}

struct CollisionId(Uuid);

impl crate::ControlPlaneIdGenerator for CollisionId {
    fn new_id(&self) -> Uuid {
        self.0
    }
}

#[tokio::test]
async fn object_put_key_collision_does_not_overwrite_or_delete_existing_bytes() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .unwrap();
    }
    let scope = test_scope(Uuid::new_v4(), "sample_module");
    setup_test_serving_namespace(&database, &scope).await;
    let storage = StorageRuntime::in_memory();
    let broker = SeaOrmArtifactDataObjectBroker::with_infrastructure(
        database.clone(),
        storage.clone(),
        ExactArtifactDataAuthorizer {
            scope: scope.clone(),
        },
        ControlPlaneInfrastructure::new(
            Arc::new(CollisionClock(chrono::Utc::now())),
            Arc::new(CollisionId(Uuid::new_v4())),
        ),
    );
    let upload = |name: &str, data: &'static [u8]| ArtifactDataObjectUpload {
        name: name.into(),
        content_type: "application/octet-stream".into(),
        data: Bytes::from_static(data),
        expected_revision: None,
        idempotency_key: Uuid::new_v4(),
    };
    broker
        .put_object(&scope, upload("original", b"original"))
        .await
        .unwrap();
    assert!(
        broker
            .put_object(&scope, upload("collision", b"other"))
            .await
            .is_err()
    );
    let original = broker
        .read_object(&scope, "original")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original.data, Bytes::from_static(b"original"));
    assert!(
        broker
            .get_object(&scope, "collision")
            .await
            .unwrap()
            .is_none()
    );

    // Inject a premature GC intent while the live object still exists.
    let stored = find_artifact_data_object(&database, &scope, "original")
        .await
        .unwrap()
        .unwrap();
    queue_artifact_data_object_gc_candidate(
        &database,
        &ControlPlaneInfrastructure::default(),
        &scope,
        &stored.storage_key,
    )
    .await
    .unwrap();
    let now = chrono::Utc::now();
    set_candidate_queued_at(
        &database,
        &stored.storage_key,
        "2024-01-01T00:00:00.000+00:00",
    )
    .await;
    let gc = SeaOrmArtifactDataObjectGcService::new(database.clone(), storage.clone());
    let mut cursor = ArtifactDataObjectGcCursor::default();
    let result = gc
        .sweep_tenant(scope.tenant_id, 10, &mut cursor)
        .await
        .unwrap();
    assert_eq!(result.deleted, 0);
    assert_eq!(result.retained, 1);
    assert_eq!(
        broker
            .read_object(&scope, "original")
            .await
            .unwrap()
            .unwrap()
            .data,
        Bytes::from_static(b"original"),
    );

    broker
        .delete_object(
            &scope,
            ArtifactDataObjectDeleteRequest {
                name: "original".into(),
                expected_revision: original.object.revision,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .unwrap();
    // Simulate a crashed worker after its external delete, before completion.
    let backend = SupportedBackend::new(database.get_database_backend()).unwrap();
    database
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            "UPDATE module_artifact_data_object_gc_candidates
         SET state = 'deleting', revision = 2, delete_started_at = ?",
            vec![backend.datetime_value(now - chrono::Duration::hours(1))],
        ))
        .await
        .unwrap();
    storage
        .objects
        .delete(&Path::from(stored.storage_key.as_str()))
        .await
        .unwrap();

    let result = gc
        .sweep_tenant(scope.tenant_id, 10, &mut cursor)
        .await
        .unwrap();
    assert_eq!(result.deleted, 1);
    assert!(
        storage
            .objects
            .head(&Path::from(stored.storage_key.as_str()))
            .await
            .is_err()
    );
    let retired_row = database
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT retired_at IS NOT NULL AS retired
                 FROM module_artifact_data_physical_keys WHERE storage_key = {}",
                backend.placeholder(1),
            ),
            vec![stored.storage_key.clone().into()],
        ))
        .await
        .unwrap()
        .unwrap();
    let retired: i64 = retired_row.try_get("", "retired").unwrap();
    assert_eq!(
        retired, 1,
        "GC must retire the physical identity before delete"
    );
    // The physical key remains allocated after the candidate and bytes disappear.
    assert!(
        broker
            .put_object(&scope, upload("after-gc", b"new"))
            .await
            .is_err()
    );
    assert!(
        database
            .execute_unprepared("DELETE FROM module_artifact_data_physical_keys")
            .await
            .is_err()
    );
    assert!(
        database
            .execute_unprepared("UPDATE module_artifact_data_physical_keys SET state = 'reserved'")
            .await
            .is_err()
    );
    assert!(
        database
            .execute_unprepared(
                "INSERT OR REPLACE INTO module_artifact_data_physical_keys
         SELECT storage_key, tenant_id, data_owner_id, namespace_instance_id, 'reserved'
         FROM module_artifact_data_physical_keys"
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn object_read_rejects_provider_size_and_digest_drift() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .unwrap();
    }
    let scope = test_scope(Uuid::new_v4(), "sample_module");
    setup_test_serving_namespace(&database, &scope).await;
    let storage = StorageRuntime::in_memory();
    let broker = SeaOrmArtifactDataObjectBroker::new(
        database.clone(),
        storage.clone(),
        ExactArtifactDataAuthorizer {
            scope: scope.clone(),
        },
    );
    broker
        .put_object(
            &scope,
            ArtifactDataObjectUpload {
                name: "original".into(),
                content_type: "application/octet-stream".into(),
                data: Bytes::from_static(b"original"),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .unwrap();
    let stored = find_artifact_data_object(&database, &scope, "original")
        .await
        .unwrap()
        .unwrap();
    let path = Path::from(stored.storage_key.as_str());

    for bytes in [
        Bytes::from(vec![0; MAX_SANDBOX_ARTIFACT_OBJECT_BYTES + 1]),
        Bytes::from_static(b"short"),
        Bytes::from_static(b"changed!"),
    ] {
        storage.objects.put(&path, bytes.into()).await.unwrap();
        assert!(matches!(
            broker.read_object(&scope, "original").await,
            Err(ArtifactDataError::ObjectIntegrity)
        ));
        assert_eq!(
            broker
                .get_object(&scope, "original")
                .await
                .unwrap()
                .unwrap(),
            stored.object
        );
    }
    storage
        .objects
        .put(&path, Bytes::from_static(b"original").into())
        .await
        .unwrap();
    assert_eq!(
        broker
            .read_object(&scope, "original")
            .await
            .unwrap()
            .unwrap()
            .data,
        Bytes::from_static(b"original")
    );
}

#[tokio::test]
async fn object_delete_is_revisioned_idempotent_and_queues_private_bytes() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("sqlite database");
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .expect("module migration");
    }
    let directory = std::env::temp_dir().join(format!("rustok-artifact-data-{}", Uuid::new_v4()));
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.to_string_lossy().into_owned(),
        base_url: "/private".to_string(),
        fsync: false,
    })
    .expect("local storage");
    let scope = test_scope(Uuid::new_v4(), "sample_module");
    setup_test_serving_namespace(&database, &scope).await;
    let broker = SeaOrmArtifactDataObjectBroker::new(
        database.clone(),
        storage.clone(),
        ExactArtifactDataAuthorizer {
            scope: scope.clone(),
        },
    );
    let put_idempotency_key = Uuid::new_v4();
    let object = broker
        .put_object(
            &scope,
            ArtifactDataObjectUpload {
                name: "exports/report.json".to_string(),
                content_type: "application/json".to_string(),
                data: Bytes::from_static(b"{}"),
                expected_revision: None,
                idempotency_key: put_idempotency_key,
            },
        )
        .await
        .expect("put object");
    let request = ArtifactDataObjectDeleteRequest {
        name: object.name.clone(),
        expected_revision: object.revision,
        idempotency_key: Uuid::new_v4(),
    };
    let deleted = broker
        .delete_object(&scope, request.clone())
        .await
        .expect("delete object");
    assert_eq!(deleted.name, object.name);
    assert_eq!(deleted.deleted_revision, object.revision);
    assert_eq!(
        broker
            .delete_object(&scope, request.clone())
            .await
            .expect("replay delete"),
        deleted
    );
    assert!(matches!(
        broker
            .delete_object(
                &scope,
                ArtifactDataObjectDeleteRequest {
                    name: "exports/other.json".to_string(),
                    expected_revision: object.revision,
                    idempotency_key: request.idempotency_key,
                },
            )
            .await,
        Err(ArtifactDataError::IdempotencyConflict)
    ));
    assert!(
        broker
            .get_object(&scope, &object.name)
            .await
            .expect("get deleted object")
            .is_none()
    );

    let row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT storage_key, state, revision, delete_started_at \
             FROM module_artifact_data_object_gc_candidates"
                .to_string(),
        ))
        .await
        .expect("query GC candidates")
        .expect("GC candidate row");
    let candidate_storage_key: String = row
        .try_get("", "storage_key")
        .expect("GC candidate storage key");
    assert_eq!(
        row.try_get::<String>("", "state")
            .expect("GC candidate state"),
        "queued"
    );
    assert_eq!(
        row.try_get::<i64>("", "revision")
            .expect("GC candidate revision"),
        1
    );
    assert_eq!(
        row.try_get::<Option<String>>("", "delete_started_at")
            .expect("GC candidate delete start"),
        None
    );
    assert!(
        storage
            .objects
            .head(&Path::from(candidate_storage_key.as_str()))
            .await
            .is_ok(),
        "queued object bytes remain until the GC claim commits"
    );

    let gc = SeaOrmArtifactDataObjectGcService::new(database.clone(), storage.clone());
    let mut cursor = ArtifactDataObjectGcCursor::default();
    let fresh = gc
        .sweep_tenant(scope.tenant_id, 10, &mut cursor)
        .await
        .unwrap();
    assert_eq!((fresh.deleted, fresh.retained), (0, 1));

    set_candidate_queued_at(
        &database,
        &candidate_storage_key,
        "2024-01-01T00:00:00.000+00:00",
    )
    .await;
    let gc_result = gc
        .sweep_tenant(scope.tenant_id, 10, &mut cursor)
        .await
        .expect("sweep queued object bytes");
    assert_eq!(gc_result.deleted, 1);
    assert_eq!(gc_result.retained, 0);
    assert!(
        storage
            .objects
            .head(&Path::from(candidate_storage_key.as_str()))
            .await
            .is_err(),
        "claimed object bytes are deleted before candidate completion is recorded"
    );
    let row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS candidate_count FROM module_artifact_data_object_gc_candidates"
                .to_string(),
        ))
        .await
        .expect("query completed GC candidates")
        .expect("GC count row");
    assert_eq!(
        row.try_get::<i64>("", "candidate_count")
            .expect("GC candidate count"),
        0
    );
    assert!(matches!(
        broker
            .delete_object(
                &scope,
                ArtifactDataObjectDeleteRequest {
                    name: object.name.clone(),
                    expected_revision: object.revision,
                    idempotency_key: Uuid::new_v4(),
                },
            )
            .await,
        Err(ArtifactDataError::RevisionConflict)
    ));

    let next_scope = ArtifactDataScope {
        policy_revision: 2,
        ..scope.clone()
    };
    let next_broker = SeaOrmArtifactDataObjectBroker::new(
        database,
        storage,
        ExactArtifactDataAuthorizer {
            scope: next_scope.clone(),
        },
    );
    next_broker
        .put_object(
            &next_scope,
            ArtifactDataObjectUpload {
                name: object.name.clone(),
                content_type: "application/json".to_string(),
                data: Bytes::from_static(b"{}"),
                expected_revision: None,
                idempotency_key: put_idempotency_key,
            },
        )
        .await
        .expect("same idempotency key under a new policy revision");
    assert!(
        next_broker
            .get_object(&next_scope, &object.name)
            .await
            .expect("get recreated object")
            .is_some()
    );
    drop(broker);
    drop(next_broker);
    if directory.exists() {
        tokio::fs::remove_dir_all(directory)
            .await
            .expect("remove test storage");
    }
}

async fn set_candidate_queued_at(
    database: &DatabaseConnection,
    storage_key: &str,
    queued_at: &str,
) {
    let update = database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_object_gc_candidates SET queued_at = ? WHERE storage_key = ?",
            [queued_at.to_string().into(), storage_key.to_string().into()],
        ))
        .await
        .unwrap();
    assert_eq!(update.rows_affected(), 1);
}

async fn queue_old_gc_fixture(
    database: &DatabaseConnection,
    storage: &StorageRuntime,
    scope: &ArtifactDataScope,
    candidate_id: u128,
    storage_key: &str,
) {
    storage
        .objects
        .put(
            &Path::from(storage_key),
            Bytes::from_static(b"private object").into(),
        )
        .await
        .unwrap();
    // Simulate the allocation evidence backfilled for historical candidates.
    reserve_private_object_key_on(
        database,
        scope.tenant_id,
        scope.data_owner_id,
        scope.namespace_instance_id,
        storage_key,
    )
    .await
    .unwrap();
    publish_private_object_key_idempotent(
        database,
        scope.tenant_id,
        scope.data_owner_id,
        scope.namespace_instance_id,
        storage_key,
    )
    .await
    .unwrap();
    let now = chrono::Utc::now();
    queue_artifact_data_object_gc_candidate(
        database,
        &ControlPlaneInfrastructure::new(
            Arc::new(CollisionClock(now)),
            Arc::new(CollisionId(Uuid::from_u128(candidate_id))),
        ),
        scope,
        storage_key,
    )
    .await
    .unwrap();
    // Exactly equal SQLite timestamps, including the zero fraction emitted by now_sql.
    set_candidate_queued_at(database, storage_key, "2024-01-01T00:00:00.000+00:00").await;
}

#[tokio::test]
async fn object_gc_never_deletes_a_legacy_named_key_without_exact_publication_evidence() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&db))
            .await
            .unwrap();
    }
    let tenant_id = Uuid::new_v4();
    let scope = test_scope(tenant_id, "candidate_owner");
    let other = test_scope(tenant_id, "different_owner");
    for item in [&scope, &other] {
        setup_test_serving_namespace(&db, item).await;
    }
    let storage = StorageRuntime::in_memory();
    for (key, foreign) in [
        ("fixtures/unallocated", false),
        ("fixtures/foreign-owned", true),
    ] {
        storage
            .objects
            .put(&Path::from(key), Bytes::from_static(b"protected").into())
            .await
            .unwrap();
        if foreign {
            reserve_private_object_key_on(
                &db,
                other.tenant_id,
                other.data_owner_id,
                other.namespace_instance_id,
                key,
            )
            .await
            .unwrap();
            publish_private_object_key_idempotent(
                &db,
                other.tenant_id,
                other.data_owner_id,
                other.namespace_instance_id,
                key,
            )
            .await
            .unwrap();
        }
        queue_artifact_data_object_gc_candidate(
            &db,
            &ControlPlaneInfrastructure::default(),
            &scope,
            key,
        )
        .await
        .unwrap();
        set_candidate_queued_at(&db, key, "2024-01-01T00:00:00.000+00:00").await;
    }
    let gc = SeaOrmArtifactDataObjectGcService::new(db, storage.clone());
    let mut cursor = ArtifactDataObjectGcCursor::default();
    let result = gc.sweep_tenant(tenant_id, 10, &mut cursor).await.unwrap();
    assert_eq!(result.deleted, 0);
    assert_eq!(result.retained, 2);
    for key in ["fixtures/unallocated", "fixtures/foreign-owned"] {
        assert!(storage.objects.head(&Path::from(key)).await.is_ok());
    }
}

#[tokio::test]
async fn object_gc_drains_past_held_prefix_and_revisits_it_after_a_finite_round() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&db))
            .await
            .unwrap();
    }
    let tenant_id = Uuid::new_v4();
    let held = test_scope(tenant_id, "held_module");
    let other = test_scope(tenant_id, "other_module");
    for scope in [&held, &other] {
        setup_test_serving_namespace(&db, scope).await;
    }
    let storage = StorageRuntime::in_memory();
    queue_old_gc_fixture(&db, &storage, &held, 1, "fixtures/held").await;
    queue_old_gc_fixture(&db, &storage, &other, 2, "fixtures/eligible").await;

    let hold_id = Uuid::new_v4();
    let hold = crate::RetentionHoldRecord {
        hold_id,
        target: crate::RetentionTarget::ArtifactDataObject {
            object_id: Uuid::new_v4(),
            namespace_instance_id: held.namespace_instance_id,
            state: crate::ArtifactObjectState::LogicallyDeleted,
        },
        kind: crate::RetentionHoldKind::LegalHold {
            reference: "fixture".into(),
        },
        created_at: chrono::Utc::now(),
    };
    crate::RetentionHoldStore::insert_hold(&db, &hold)
        .await
        .unwrap();

    // An unrelated row with an unreadable enum payload must not abort the page.
    db.execute_unprepared(
        r#"INSERT INTO module_retention_holds
            (hold_id, target_type, target_identity, target, kind, created_at)
         VALUES ('c0030510-b393-40d0-8622-f2343eeec544', 'diagnostic_log', 'unrelated',
                 '{"target_type":"DiagnosticLog"}', '{"unknown_kind":{}}',
                 '2024-01-01T00:00:00.000+00:00')"#,
    )
    .await
    .unwrap();

    let gc = SeaOrmArtifactDataObjectGcService::new(db.clone(), storage.clone());
    let mut cursor = ArtifactDataObjectGcCursor::default();
    let first = gc.sweep_tenant(tenant_id, 1, &mut cursor).await.unwrap();
    assert_eq!((first.retained, first.deleted), (1, 0));
    assert!(!cursor.is_idle());
    assert_eq!(
        gc.sweep_tenant(Uuid::new_v4(), 1, &mut cursor).await,
        Err(ArtifactDataError::InvalidObject)
    );

    queue_old_gc_fixture(&db, &storage, &other, 3, "fixtures/appended").await;
    let second = gc.sweep_tenant(tenant_id, 1, &mut cursor).await.unwrap();
    assert_eq!((second.retained, second.deleted), (0, 1));
    assert!(
        cursor.is_idle(),
        "appends must not extend an existing round"
    );
    assert!(
        storage
            .objects
            .head(&Path::from("fixtures/held"))
            .await
            .is_ok()
    );
    assert!(
        storage
            .objects
            .head(&Path::from("fixtures/eligible"))
            .await
            .is_err()
    );
    assert!(
        storage
            .objects
            .head(&Path::from("fixtures/appended"))
            .await
            .is_ok()
    );

    assert!(
        crate::RetentionHoldStore::delete_hold(&db, hold_id)
            .await
            .unwrap()
    );
    // A hold admitted between pages is visible on the next visit, even
    // when it has elapsed but remains in the durable ledger.
    let late_hold_id = Uuid::new_v4();
    crate::RetentionHoldStore::insert_hold(
        &db,
        &crate::RetentionHoldRecord {
            hold_id: late_hold_id,
            kind: crate::RetentionHoldKind::ActiveRolloutWindow {
                operation_id: Uuid::new_v4(),
                expires_at: chrono::Utc::now() - chrono::Duration::minutes(1),
            },
            ..hold
        },
    )
    .await
    .unwrap();
    let blocked = gc.sweep_tenant(tenant_id, 1, &mut cursor).await.unwrap();
    assert_eq!((blocked.retained, blocked.deleted), (1, 0));
    assert!(
        storage
            .objects
            .head(&Path::from("fixtures/held"))
            .await
            .is_ok()
    );
    let last = gc.sweep_tenant(tenant_id, 1, &mut cursor).await.unwrap();
    assert_eq!(last.deleted, 1);
    assert!(cursor.is_idle());
    assert!(
        storage
            .objects
            .head(&Path::from("fixtures/appended"))
            .await
            .is_err()
    );

    assert!(
        crate::RetentionHoldStore::delete_hold(&db, late_hold_id)
            .await
            .unwrap()
    );
    let retried = gc.sweep_tenant(tenant_id, 1, &mut cursor).await.unwrap();
    assert_eq!(retried.deleted, 1);
    assert!(cursor.is_idle());
    assert!(
        storage
            .objects
            .head(&Path::from("fixtures/held"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn object_and_staging_quotas_are_namespace_wide_and_reclaimable() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("sqlite database");
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .expect("module migration");
    }
    let directory =
        std::env::temp_dir().join(format!("rustok-artifact-data-quota-{}", Uuid::new_v4()));
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.to_string_lossy().into_owned(),
        base_url: "/private".to_string(),
        fsync: false,
    })
    .expect("local storage");
    let scope = ArtifactDataScope {
        policy_revision: 5,
        ..test_scope(Uuid::new_v4(), "quota_module")
    };
    setup_test_serving_namespace(&database, &scope).await;
    let quota = ArtifactDataQuota {
        max_objects: 1,
        max_object_bytes: 4,
        max_upload_sessions: 1,
        max_staging_bytes: 4,
        ..ArtifactDataQuota::default()
    };
    let authorizer = ExactArtifactDataAuthorizer {
        scope: scope.clone(),
    };
    let broker = SeaOrmArtifactDataObjectBroker::with_infrastructure_and_quota(
        database.clone(),
        storage.clone(),
        authorizer.clone(),
        ControlPlaneInfrastructure::default(),
        quota,
    );
    let first = broker
        .put_object(
            &scope,
            ArtifactDataObjectUpload {
                name: "objects/one.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                data: Bytes::from_static(b"1234"),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect("first object");
    let object_count_error = broker
        .put_object(
            &scope,
            ArtifactDataObjectUpload {
                name: "objects/two.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                data: Bytes::from_static(b"1"),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect_err("second object must exceed count quota");
    assert!(matches!(
        object_count_error,
        ArtifactDataError::QuotaExceeded {
            resource: "objects",
            limit: 1,
            attempted: 2,
        }
    ));
    let object_byte_error = broker
        .put_object(
            &scope,
            ArtifactDataObjectUpload {
                name: first.name.clone(),
                content_type: first.content_type.clone(),
                data: Bytes::from_static(b"12345"),
                expected_revision: Some(first.revision),
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect_err("replacement must exceed object byte quota");
    assert!(matches!(
        object_byte_error,
        ArtifactDataError::QuotaExceeded {
            resource: "object_bytes",
            limit: 4,
            attempted: 5,
        }
    ));
    broker
        .delete_object(
            &scope,
            ArtifactDataObjectDeleteRequest {
                name: first.name,
                expected_revision: first.revision,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect("object delete releases quota");
    broker
        .put_object(
            &scope,
            ArtifactDataObjectUpload {
                name: "objects/two.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                data: Bytes::from_static(b"1234"),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect("object fits after delete");

    let uploads = SeaOrmArtifactDataObjectUploadService::with_infrastructure_and_quota(
        database,
        storage,
        authorizer,
        ControlPlaneInfrastructure::default(),
        quota,
    );
    let session = uploads
        .begin(
            &scope,
            ArtifactDataObjectUploadSessionRequest {
                name: "uploads/one.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect("first upload session");
    let session_error = uploads
        .begin(
            &scope,
            ArtifactDataObjectUploadSessionRequest {
                name: "uploads/two.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect_err("second active session must exceed quota");
    assert!(matches!(
        session_error,
        ArtifactDataError::QuotaExceeded {
            resource: "upload_sessions",
            limit: 1,
            attempted: 2,
        }
    ));
    uploads
        .append_chunk(
            &scope,
            ArtifactDataObjectUploadChunk {
                session_id: session.session_id,
                sequence: 0,
                data: Bytes::from_static(b"1234"),
            },
        )
        .await
        .expect("staging chunk at quota");
    let staging_error = uploads
        .append_chunk(
            &scope,
            ArtifactDataObjectUploadChunk {
                session_id: session.session_id,
                sequence: 1,
                data: Bytes::from_static(b"5"),
            },
        )
        .await
        .expect_err("staging bytes must exceed quota");
    assert!(matches!(
        staging_error,
        ArtifactDataError::QuotaExceeded {
            resource: "staging_bytes",
            limit: 4,
            attempted: 5,
        }
    ));
    drop(broker);
    drop(uploads);
    if directory.exists() {
        tokio::fs::remove_dir_all(directory)
            .await
            .expect("remove quota test storage");
    }
}

#[test]
fn sandbox_object_data_adapter_keeps_list_continuations_inside_the_prefix() {
    let mut call = CapabilityCall {
        execution_id: Uuid::new_v4(),
        subject: SandboxSubject::ModuleArtifact {
            installation_id: Uuid::new_v4(),
            slug: "sample_module".to_string(),
            version: "1.0.0".to_string(),
            digest: "sha256:sample".to_string(),
        },
        context: CapabilityCallContext {
            phase: ExecutionPhase::Manual,
            tenant_id: Some(Uuid::new_v4()),
            actor_id: None,
            trace_id: None,
            idempotency_key: None,
        },
        capability: CapabilityName::new("platform.data.objects").expect("capability name"),
        operation: "list".to_string(),
        input: json!({
            "prefix": "exports/",
            "after_name": "exports/report.json",
            "limit": 10
        }),
    };
    assert!(matches!(
        decode_object_data_capability_call(&call),
        Ok(ObjectDataCapabilityCall::List { .. })
    ));

    call.input = json!({
        "prefix": "exports/",
        "after_name": "private/report.json",
        "limit": 10
    });
    assert!(decode_object_data_capability_call(&call).is_err());
}

struct TestObjectEffectFence {
    deny_on_lock: usize,
    locks: Arc<std::sync::atomic::AtomicUsize>,
}

struct TestObjectEffectGuard {
    deny_commit: bool,
}

#[async_trait]
impl crate::ArtifactSqlEffectFence for TestObjectEffectFence {
    async fn lock_on(
        &self,
        tx: &DatabaseTransaction,
    ) -> SandboxResult<Box<dyn crate::ArtifactSqlEffectCommitGuard>> {
        tx.execute_unprepared("INSERT INTO test_effect_authority (marker) VALUES (1)")
            .await
            .expect("transaction-local object authority marker");
        let lock = self.locks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        Ok(Box::new(TestObjectEffectGuard {
            deny_commit: lock == self.deny_on_lock,
        }))
    }
}

#[async_trait]
impl crate::ArtifactSqlEffectCommitGuard for TestObjectEffectGuard {
    async fn check_before_commit(&self, tx: &DatabaseTransaction) -> SandboxResult<()> {
        let row = tx
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS n FROM test_effect_authority".to_string(),
            ))
            .await
            .expect("read transaction-local object authority")
            .expect("object authority table");
        assert!(row.try_get::<i64>("", "n").expect("authority count") > 0);
        if self.deny_commit {
            return Err(SandboxError::CapabilityDenied(
                CapabilityName::new("platform.data.objects").expect("capability name"),
            ));
        }
        Ok(())
    }
}

fn test_object_effect_fence(deny_on_lock: usize) -> Arc<dyn crate::ArtifactSqlEffectFence> {
    Arc::new(TestObjectEffectFence {
        deny_on_lock,
        locks: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    })
}

struct TestObjectEffectAuthorizer {
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl crate::ArtifactSqlEffectAuthorizer for TestObjectEffectAuthorizer {
    async fn prepare(
        &self,
        call: &CapabilityCall,
    ) -> SandboxResult<Box<dyn crate::ArtifactSqlEffectFence>> {
        assert_eq!(call.capability.as_str(), "platform.data.objects");
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Box::new(TestObjectEffectFence {
            deny_on_lock: 1,
            locks: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }))
    }
}

#[tokio::test]
async fn object_capability_prepares_and_uses_the_effect_authority() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("sqlite database");
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .expect("module migration");
    }
    database
        .execute_unprepared("CREATE TABLE test_effect_authority (marker INTEGER NOT NULL)")
        .await
        .expect("effect authority table");
    let directory =
        std::env::temp_dir().join(format!("rustok-object-capability-fence-{}", Uuid::new_v4()));
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.to_string_lossy().into_owned(),
        base_url: "/private".to_string(),
        fsync: false,
    })
    .expect("local storage");
    let scope = ArtifactDataScope {
        policy_revision: 5,
        ..test_scope(Uuid::new_v4(), "object_capability_fence")
    };
    setup_test_serving_namespace(&database, &scope).await;
    let authorizer = Arc::new(TestObjectEffectAuthorizer {
        calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    });
    let calls = Arc::clone(&authorizer.calls);
    let broker = SeaOrmArtifactDataObjectCapabilityBroker::with_infrastructure_and_quota(
        database.clone(),
        storage.clone(),
        ExactArtifactDataAuthorizer {
            scope: scope.clone(),
        },
        scope.clone(),
        ControlPlaneInfrastructure::default(),
        ArtifactDataQuota::default(),
    )
    .with_sql_effect_authorizer(Some(authorizer));
    let capability = CapabilityName::new("platform.data.objects").expect("capability name");
    let call = CapabilityCall {
        execution_id: Uuid::new_v4(),
        subject: SandboxSubject::ModuleArtifact {
            installation_id: Uuid::new_v4(),
            slug: scope.module_slug.clone(),
            version: "1.0.0".to_string(),
            digest: format!("sha256:{}", "a".repeat(64)),
        },
        context: rustok_sandbox::CapabilityCallContext {
            phase: rustok_sandbox::ExecutionPhase::Manual,
            tenant_id: Some(scope.tenant_id),
            actor_id: None,
            trace_id: None,
            idempotency_key: None,
        },
        capability: capability.clone(),
        operation: "begin_upload".to_string(),
        input: json!({
            "name": "uploads/fenced.bin",
            "content_type": "application/octet-stream",
            "idempotency_key": Uuid::new_v4().to_string(),
        }),
    };
    let grant = CapabilityGrant {
        name: capability,
        constraints: json!({
            "object_prefixes": ["uploads/"],
            "operations": ["begin_upload"],
        }),
    };
    assert!(matches!(
        decode_object_data_capability_call(&call),
        Ok(ObjectDataCapabilityCall::BeginUpload { .. })
    ));
    assert!(
        broker.invoke(&call, &grant).await.is_err(),
        "the owner effect fence must deny the upload-session commit"
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let session_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS n FROM module_artifact_data_object_upload_sessions".to_string(),
        ))
        .await
        .expect("upload session count")
        .expect("upload session count row");
    assert_eq!(session_count.try_get::<i64>("", "n").unwrap(), 0);
    drop(broker);
    if directory.exists() {
        tokio::fs::remove_dir_all(directory)
            .await
            .expect("remove object capability test storage");
    }
}

#[tokio::test]
async fn object_and_upload_effect_fences_reject_stale_commits() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("sqlite database");
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .expect("module migration");
    }
    database
        .execute_unprepared("CREATE TABLE test_effect_authority (marker INTEGER NOT NULL)")
        .await
        .expect("effect authority table");
    let directory =
        std::env::temp_dir().join(format!("rustok-artifact-object-fence-{}", Uuid::new_v4()));
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.to_string_lossy().into_owned(),
        base_url: "/private".to_string(),
        fsync: false,
    })
    .expect("local storage");
    let scope = ArtifactDataScope {
        policy_revision: 5,
        ..test_scope(Uuid::new_v4(), "object_fence_module")
    };
    setup_test_serving_namespace(&database, &scope).await;
    let authorizer = ExactArtifactDataAuthorizer {
        scope: scope.clone(),
    };
    let broker = SeaOrmArtifactDataObjectBroker::with_infrastructure_and_quota(
        database.clone(),
        storage.clone(),
        authorizer.clone(),
        ControlPlaneInfrastructure::default(),
        ArtifactDataQuota::default(),
    );

    let denied_put = broker
        .clone()
        .with_effect_fence(test_object_effect_fence(2));
    assert_eq!(
        denied_put
            .put_object(
                &scope,
                ArtifactDataObjectUpload {
                    name: "objects/denied.bin".to_string(),
                    content_type: "application/octet-stream".to_string(),
                    data: Bytes::from_static(b"private"),
                    expected_revision: None,
                    idempotency_key: Uuid::new_v4(),
                },
            )
            .await
            .expect_err("denied object commit"),
        ArtifactDataError::PolicyDenied
    );
    let object_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS n FROM module_artifact_data_objects".to_string(),
        ))
        .await
        .expect("object count query")
        .expect("object count row");
    assert_eq!(object_count.try_get::<i64>("", "n").unwrap(), 0);

    let stored = broker
        .put_object(
            &scope,
            ArtifactDataObjectUpload {
                name: "objects/delete.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                data: Bytes::from_static(b"keep"),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect("store object before delete denial");
    let denied_delete = broker
        .clone()
        .with_effect_fence(test_object_effect_fence(1));
    assert_eq!(
        denied_delete
            .delete_object(
                &scope,
                ArtifactDataObjectDeleteRequest {
                    name: stored.name.clone(),
                    expected_revision: stored.revision,
                    idempotency_key: Uuid::new_v4(),
                },
            )
            .await
            .expect_err("denied object delete"),
        ArtifactDataError::PolicyDenied
    );
    assert!(
        broker
            .get_object(&scope, &stored.name)
            .await
            .expect("object still readable")
            .is_some()
    );

    let uploads = SeaOrmArtifactDataObjectUploadService::with_infrastructure_and_quota(
        database.clone(),
        storage.clone(),
        authorizer,
        ControlPlaneInfrastructure::default(),
        ArtifactDataQuota::default(),
    );
    let denied_begin = uploads
        .clone()
        .with_effect_fence(test_object_effect_fence(1));
    assert_eq!(
        denied_begin
            .begin(
                &scope,
                ArtifactDataObjectUploadSessionRequest {
                    name: "uploads/denied.bin".to_string(),
                    content_type: "application/octet-stream".to_string(),
                    expected_revision: None,
                    idempotency_key: Uuid::new_v4(),
                },
            )
            .await
            .expect_err("denied upload session"),
        ArtifactDataError::PolicyDenied
    );

    let session = uploads
        .begin(
            &scope,
            ArtifactDataObjectUploadSessionRequest {
                name: "uploads/resume.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect("upload session");
    let denied_append = uploads
        .clone()
        .with_effect_fence(test_object_effect_fence(2));
    assert_eq!(
        denied_append
            .append_chunk(
                &scope,
                ArtifactDataObjectUploadChunk {
                    session_id: session.session_id,
                    sequence: 0,
                    data: Bytes::from_static(b"chunk"),
                },
            )
            .await
            .expect_err("denied upload chunk"),
        ArtifactDataError::PolicyDenied
    );
    let chunk_count = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            format!(
                "SELECT COUNT(*) AS n FROM module_artifact_data_object_upload_chunks WHERE session_id = '{}'",
                session.session_id
            ),
        ))
        .await
        .expect("chunk count query")
        .expect("chunk count row");
    assert_eq!(chunk_count.try_get::<i64>("", "n").unwrap(), 0);

    let denied_complete = uploads
        .clone()
        .with_effect_fence(test_object_effect_fence(2));
    assert_eq!(
        denied_complete
            .complete(
                &scope,
                ArtifactDataObjectUploadCompleteRequest {
                    session_id: session.session_id,
                    size_bytes: 5,
                    digest_sha256: crate::installation::sha256_digest(b"chunk"),
                },
            )
            .await
            .expect_err("denied upload completion claim"),
        ArtifactDataError::PolicyDenied
    );
    let status = database
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            format!(
                "SELECT status FROM module_artifact_data_object_upload_sessions WHERE session_id = '{}'",
                session.session_id
            ),
        ))
        .await
        .expect("upload status query")
        .expect("upload status row");
    assert_eq!(status.try_get::<String>("", "status").unwrap(), "open");

    drop(uploads);
    drop(broker);
    if directory.exists() {
        tokio::fs::remove_dir_all(directory)
            .await
            .expect("remove object fence test storage");
    }
}

#[tokio::test]
async fn upload_completion_and_begin_replay_use_the_idempotency_key() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("sqlite database");
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .expect("module migration");
    }
    let directory =
        std::env::temp_dir().join(format!("rustok-artifact-upload-replay-{}", Uuid::new_v4()));
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.to_string_lossy().into_owned(),
        base_url: "/private".to_string(),
        fsync: false,
    })
    .expect("local storage");
    let scope = ArtifactDataScope {
        policy_revision: 5,
        ..test_scope(Uuid::new_v4(), "upload_replay_module")
    };
    setup_test_serving_namespace(&database, &scope).await;
    let uploads = SeaOrmArtifactDataObjectUploadService::with_infrastructure_and_quota(
        database,
        storage,
        ExactArtifactDataAuthorizer {
            scope: scope.clone(),
        },
        ControlPlaneInfrastructure::default(),
        ArtifactDataQuota::default(),
    );
    let idempotency_key = Uuid::from_u128(1);
    let begin_request = ArtifactDataObjectUploadSessionRequest {
        name: "uploads/final.bin".to_string(),
        content_type: "application/octet-stream".to_string(),
        expected_revision: None,
        idempotency_key,
    };
    let session = uploads
        .begin(&scope, begin_request.clone())
        .await
        .expect("begin upload");
    assert_ne!(session.session_id, idempotency_key);
    let payload = b"verified upload";
    uploads
        .append_chunk(
            &scope,
            ArtifactDataObjectUploadChunk {
                session_id: session.session_id,
                sequence: 0,
                data: Bytes::copy_from_slice(payload),
            },
        )
        .await
        .expect("append upload chunk");
    let complete_request = ArtifactDataObjectUploadCompleteRequest {
        session_id: session.session_id,
        size_bytes: payload.len() as u64,
        digest_sha256: crate::installation::sha256_digest(payload),
    };
    let completed = uploads
        .complete(&scope, complete_request.clone())
        .await
        .expect("complete upload");
    assert_eq!(
        uploads
            .complete(&scope, complete_request)
            .await
            .expect("replay completed upload"),
        completed
    );
    let replayed_session = uploads
        .begin(&scope, begin_request)
        .await
        .expect("replay completed begin request");
    assert_eq!(replayed_session.session_id, session.session_id);
    assert_eq!(replayed_session.completed_object, Some(completed));
    drop(uploads);
    if directory.exists() {
        tokio::fs::remove_dir_all(directory)
            .await
            .expect("remove upload replay test storage");
    }
}

#[tokio::test]
async fn upload_chunk_replay_does_not_acknowledge_a_purged_namespace() {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("sqlite database");
    crate::migrations::install_sqlite_platform_state_fixture(&database)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&sea_orm_migration::SchemaManager::new(&database))
            .await
            .expect("module migration");
    }
    let directory =
        std::env::temp_dir().join(format!("rustok-artifact-upload-purge-{}", Uuid::new_v4()));
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.to_string_lossy().into_owned(),
        base_url: "/private".to_string(),
        fsync: false,
    })
    .expect("local storage");
    let scope = ArtifactDataScope {
        policy_revision: 5,
        ..test_scope(Uuid::new_v4(), "upload_purge_module")
    };
    setup_test_serving_namespace(&database, &scope).await;
    let uploads = SeaOrmArtifactDataObjectUploadService::with_infrastructure_and_quota(
        database.clone(),
        storage,
        ExactArtifactDataAuthorizer {
            scope: scope.clone(),
        },
        ControlPlaneInfrastructure::default(),
        ArtifactDataQuota::default(),
    );
    let session = uploads
        .begin(
            &scope,
            ArtifactDataObjectUploadSessionRequest {
                name: "uploads/purge.bin".to_string(),
                content_type: "application/octet-stream".to_string(),
                expected_revision: None,
                idempotency_key: Uuid::new_v4(),
            },
        )
        .await
        .expect("begin upload");
    let chunk = ArtifactDataObjectUploadChunk {
        session_id: session.session_id,
        sequence: 0,
        data: Bytes::from_static(b"chunk"),
    };
    uploads
        .append_chunk(&scope, chunk.clone())
        .await
        .expect("append initial chunk");
    database
        .execute_unprepared(&format!(
            "DELETE FROM module_artifact_data_owner_references
             WHERE tenant_id = '{}' AND data_owner_id = '{}' AND namespace_instance_id = '{}'",
            scope.tenant_id, scope.data_owner_id, scope.namespace_instance_id
        ))
        .await
        .expect("retire namespace owner reference");
    assert_eq!(
        uploads
            .append_chunk(&scope, chunk)
            .await
            .expect_err("a purged namespace must not acknowledge a duplicate chunk"),
        ArtifactDataError::NamespacePurged
    );
    drop(uploads);
    if directory.exists() {
        tokio::fs::remove_dir_all(directory)
            .await
            .expect("remove upload purge test storage");
    }
}
