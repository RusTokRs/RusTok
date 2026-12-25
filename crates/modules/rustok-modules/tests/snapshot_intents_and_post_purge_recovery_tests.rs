//! Runtime evidence for owner-scoped snapshot copies and isolated restore.
//! This does not attest post-purge recovery verification, cutover, or fleet fences.

use async_trait::async_trait;
use chrono::Utc;
use object_store::{ObjectStoreExt, path::Path};
use rustok_core::MigrationSource;
use rustok_modules::data_snapshot_intents::{
    SnapshotIntentError, SnapshotPutDisposition, SnapshotPutEffectIdentity,
    SnapshotPutReconciliation, SnapshotPutReconciliationAuthorizer,
};
use rustok_modules::{
    ArtifactDataError, ArtifactDataQuota, ArtifactDataRestoreCancelRequest,
    ArtifactDataRestoreCleanupAuthorizer, ArtifactDataRestoreCleanupEvidence,
    ArtifactDataRestoreCleanupPreflight, ArtifactDataRestoreDeleteIdentity,
    ArtifactDataRestoreDeleteReconciliation, ArtifactDataRestoreRequest, ArtifactDataScope,
    ArtifactDataSnapshotAuthorizer, ArtifactDataSnapshotCollectionAuthorizer,
    ArtifactDataSnapshotCollectionRequest, ArtifactDataSnapshotCollectionRule,
    ArtifactDataSnapshotCreateRequest, ArtifactDataSnapshotIntentService, ModuleCommandContext,
    ModulesModule, SeaOrmArtifactDataSnapshotCollectionService, SeaOrmArtifactDataSnapshotService,
    SnapshotArtifactDataSnapshotCollectionPolicy,
};
use rustok_storage::{LocalStorageConfig, ObjectKey, ObjectScope, ObjectZone, StorageRuntime};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use uuid::Uuid;

struct FixturePolicy {
    db: DatabaseConnection,
    tenant_id: Uuid,
    actor_id: Uuid,
    owner_id: Uuid,
}

impl FixturePolicy {
    async fn check(
        &self,
        scope: &ArtifactDataScope,
        context: &ModuleCommandContext,
    ) -> Result<(), ArtifactDataError> {
        if scope.tenant_id != self.tenant_id
            || context.tenant_id != Some(self.tenant_id)
            || context.actor_id != self.actor_id
            || scope.data_owner_id != self.owner_id
            || scope.policy_revision != 1
        {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        let row = self.db.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "SELECT 1 FROM module_artifact_data_namespaces WHERE tenant_id = ?1 AND data_owner_id = ?2
             AND namespace_instance_id = ?3 AND data_contract_digest = ?4",
            vec![scope.tenant_id.to_string().into(),scope.data_owner_id.to_string().into(),
                 scope.namespace_instance_id.to_string().into(),scope.data_contract_digest.clone().into()]))
            .await.map_err(|e| ArtifactDataError::Storage(e.to_string()))?;
        if row.is_none() {
            return Err(ArtifactDataError::RestorePrecondition);
        }
        Ok(())
    }
}

#[async_trait]
impl ArtifactDataSnapshotAuthorizer for FixturePolicy {
    async fn authorize_snapshot(
        &self,
        request: &ArtifactDataSnapshotCreateRequest,
    ) -> Result<(), ArtifactDataError> {
        self.check(&request.scope, &request.context).await
    }
    async fn authorize_restore(
        &self,
        request: &ArtifactDataRestoreRequest,
    ) -> Result<ArtifactDataQuota, ArtifactDataError> {
        self.check(&request.target, &request.context).await?;
        Ok(ArtifactDataQuota::default())
    }
    async fn authorize_cancel_restore_on(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        request: &ArtifactDataRestoreCancelRequest,
    ) -> Result<(), ArtifactDataError> {
        // Use only in-memory policy here; SQLite may have one connection.
        if request.context.tenant_id != Some(self.tenant_id)
            || request.context.actor_id != self.actor_id
            || request.restore.target.tenant_id != self.tenant_id
            || request.restore.target.data_owner_id != self.owner_id
        {
            return Err(ArtifactDataError::PolicyDenied);
        }
        Ok(())
    }
}

#[async_trait]
impl ArtifactDataSnapshotCollectionAuthorizer for FixturePolicy {
    async fn authorize_collection(
        &self,
        request: &ArtifactDataSnapshotCollectionRequest,
    ) -> Result<(), ArtifactDataError> {
        if request.tenant_id != self.tenant_id
            || request.context.tenant_id != Some(self.tenant_id)
            || request.context.actor_id != self.actor_id
        {
            return Err(ArtifactDataError::SnapshotCollectionPrecondition);
        }
        Ok(())
    }
}

struct FixturePutVerifier {
    tenant_id: Uuid,
    attestor_id: Uuid,
    effect_id: Uuid,
    storage_key: String,
}

#[async_trait]
impl SnapshotPutReconciliationAuthorizer for FixturePutVerifier {
    async fn authorize_reconciliation_on(
        &self,
        _: &sea_orm::DatabaseTransaction,
        request: &SnapshotPutReconciliation,
        identity: &SnapshotPutEffectIdentity,
    ) -> Result<(), SnapshotIntentError> {
        if request.tenant_id != self.tenant_id
            || request.attestor_id != self.attestor_id
            || identity.tenant_id != self.tenant_id
            || identity.effect_id != self.effect_id
            || identity.target_storage_key != self.storage_key
        {
            return Err(SnapshotIntentError::AuthorizationDenied);
        }
        // Fixture controls all writes. Production must verify external evidence.
        Ok(())
    }
}

struct FixtureCleanupVerifier {
    allowed: bool,
    storage: StorageRuntime,
}

#[async_trait]
impl ArtifactDataRestoreCleanupAuthorizer for FixtureCleanupVerifier {
    async fn authorize_cleanup_on(
        &self,
        _: &sea_orm::DatabaseTransaction,
        _: &ArtifactDataRestoreCancelRequest,
        storage: &StorageRuntime,
        preflight: &ArtifactDataRestoreCleanupPreflight,
        keys: &[String],
        evidence: &ArtifactDataRestoreCleanupEvidence,
    ) -> Result<(), ArtifactDataError> {
        if !self.allowed
            || !std::sync::Arc::ptr_eq(&self.storage.objects, &storage.objects)
            || preflight.inventory_digest != evidence.inventory_digest
            || keys.len() as u64 != preflight.reserved_objects
        {
            return Err(ArtifactDataError::PolicyDenied);
        }
        Ok(())
    }

    async fn authorize_delete_reconciliation_on(
        &self,
        _: &sea_orm::DatabaseTransaction,
        storage: &StorageRuntime,
        identity: &ArtifactDataRestoreDeleteIdentity,
        attestation: &ArtifactDataRestoreDeleteReconciliation,
    ) -> Result<(), ArtifactDataError> {
        if !self.allowed
            || !std::sync::Arc::ptr_eq(&self.storage.objects, &storage.objects)
            || identity.storage_key != attestation.storage_key
        {
            return Err(ArtifactDataError::PolicyDenied);
        }
        Ok(())
    }

    async fn authorize_finalization_on(
        &self,
        _: &sea_orm::DatabaseTransaction,
        _: &ArtifactDataRestoreCancelRequest,
        _: &StorageRuntime,
        _: &rustok_modules::ArtifactDataRestoreCleanupAbsence,
        _: &[String],
        _: &str,
    ) -> Result<(), ArtifactDataError> {
        if self.allowed {
            Ok(())
        } else {
            Err(ArtifactDataError::PolicyDenied)
        }
    }
}

struct FixtureRoot(PathBuf);

impl FixtureRoot {
    fn new() -> Self {
        let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target");
        std::fs::create_dir_all(&target).expect("workspace target");
        let target = target.canonicalize().expect("absolute workspace target");
        let path = target.join(format!("snapshot-fixture-{}", Uuid::new_v4()));
        std::fs::create_dir(&path).expect("fixture storage root");
        assert!(path.starts_with(&target));
        Self(path)
    }
}

impl Drop for FixtureRoot {
    fn drop(&mut self) {
        let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target")
            .canonicalize()
            .expect("workspace target");
        assert!(self.0.starts_with(target));
        std::fs::remove_dir_all(&self.0).expect("remove isolated fixture root");
    }
}

async fn execute(db: &DatabaseConnection, sql: &str, values: Vec<sea_orm::Value>) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        sql,
        values,
    ))
    .await
    .expect("fixture SQL");
}

async fn scalar(db: &DatabaseConnection, sql: &str) -> i64 {
    db.query_one_raw(Statement::from_string(DbBackend::Sqlite, sql))
        .await
        .expect("scalar SQL")
        .expect("scalar row")
        .try_get("", "value")
        .expect("scalar value")
}

async fn scalar_with(db: &DatabaseConnection, sql: &str, values: Vec<sea_orm::Value>) -> i64 {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        sql,
        values,
    ))
    .await
    .expect("parameterized scalar SQL")
    .expect("parameterized scalar row")
    .try_get("", "value")
    .expect("parameterized scalar value")
}

#[tokio::test]
async fn snapshot_restore_reuses_reserved_keys_and_preserves_tombstones_and_holds() {
    let db = Database::connect("sqlite::memory:").await.expect("sqlite");
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("outbox");
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&SchemaManager::new(&db))
            .await
            .expect("module migration");
    }
    let root = FixtureRoot::new();
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: root.0.display().to_string(),
        fsync: true,
        ..Default::default()
    })
    .expect("real local storage");
    let tenant_id = Uuid::new_v4();
    let owner_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let source = ArtifactDataScope {
        tenant_id,
        data_owner_id: owner_id,
        namespace_instance_id: Uuid::new_v4(),
        data_contract_digest: format!(
            "sha256:{}",
            hex::encode(Sha256::digest(b"fixture data contract"))
        ),
        module_slug: "snapshot_module".into(),
        data_contract_revision: 1,
        policy_revision: 1,
    };
    let target = ArtifactDataScope {
        namespace_instance_id: Uuid::new_v4(),
        ..source.clone()
    };
    let now = Utc::now();
    for (scope, state) in [(&source, "serving"), (&target, "staging")] {
        execute(&db,"INSERT INTO module_artifact_data_namespaces
            (tenant_id,data_owner_id,namespace_instance_id,module_slug,data_contract_revision,data_contract_digest,
             state,namespace_revision,purged_at,created_at,updated_at) VALUES (?1,?2,?3,?4,1,?5,?6,1,NULL,?7,?7)",
            vec![tenant_id.to_string().into(),owner_id.to_string().into(),scope.namespace_instance_id.to_string().into(),
                 scope.module_slug.clone().into(),scope.data_contract_digest.clone().into(),state.into(),now.into()]).await;
    }
    execute(
        &db,
        "INSERT INTO module_artifact_data_owner_references VALUES (?1,?2,?3,1)",
        vec![
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
        ],
    )
    .await;
    execute(
        &db,
        "INSERT INTO module_artifact_data VALUES (?1,?2,?3,'record','{\"answer\":42}',13,3,?4)",
        vec![
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
            now.into(),
        ],
    )
    .await;
    execute(
        &db,
        "INSERT INTO module_artifact_data_indexes VALUES (?1,?2,?3,'answer','42','record')",
        vec![
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
        ],
    )
    .await;
    execute(
        &db,
        "INSERT INTO module_artifact_data_index_contracts VALUES (?1,?2,?3,?4,?5)",
        vec![
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
            format!(
                "sha256:{}",
                hex::encode(Sha256::digest(b"fixture answer index contract"))
            )
            .into(),
            now.into(),
        ],
    )
    .await;
    let bytes = bytes::Bytes::from_static(b"actual snapshot payload");
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
    let source_key = ObjectKey::chronological(
        "module-artifact-data",
        ObjectZone::Objects,
        ObjectScope::Namespace {
            tenant_id,
            owner_id,
            instance_id: source.namespace_instance_id,
        },
        now,
        Uuid::new_v4(),
        "bin",
    )
    .expect("source private key")
    .to_string();
    storage
        .objects
        .put(&Path::from(source_key.as_str()), bytes.clone().into())
        .await
        .expect("publish source bytes");
    execute(&db,"INSERT INTO module_artifact_data_objects
        (tenant_id,data_owner_id,namespace_instance_id,object_name,storage_key,content_type,size_bytes,digest_sha256,
         revision,created_at,updated_at) VALUES (?1,?2,?3,'payload',?4,'application/octet-stream',?5,?6,4,?7,?7)",
        vec![tenant_id.to_string().into(),owner_id.to_string().into(),source.namespace_instance_id.to_string().into(),
             source_key.clone().into(),i64::try_from(bytes.len()).expect("size").into(),digest.into(),now.into()]).await;
    execute(
        &db,
        "INSERT INTO module_artifact_data_physical_keys
         (storage_key,tenant_id,data_owner_id,namespace_instance_id,state)
         VALUES (?1,?2,?3,?4,'reserved')",
        vec![
            source_key.clone().into(),
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
        ],
    )
    .await;
    execute(
        &db,
        "UPDATE module_artifact_data_physical_keys SET state='published' WHERE storage_key=?1",
        vec![source_key.clone().into()],
    )
    .await;
    let context = ModuleCommandContext {
        actor_id,
        tenant_id: Some(tenant_id),
        trace_id: "test:snapshot-intents".into(),
        correlation_id: Uuid::new_v4(),
        idempotency_key: Uuid::new_v4(),
    };
    let service = SeaOrmArtifactDataSnapshotService::new(
        db.clone(),
        storage.clone(),
        FixturePolicy {
            db: db.clone(),
            tenant_id,
            actor_id,
            owner_id,
        },
    );
    let create = ArtifactDataSnapshotCreateRequest {
        scope: source.clone(),
        expected_namespace_revision: 1,
        context: context.clone(),
        reason: "Capture fixture".into(),
        retain_until: now + chrono::Duration::days(1),
        legal_hold: false,
    };
    let snapshot = service
        .create(create.clone())
        .await
        .expect("copy and finalize actual snapshot");
    assert_eq!(
        service
            .create(create.clone())
            .await
            .expect("exact snapshot replay"),
        snapshot
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_copy_intents"
        )
        .await,
        1
    );
    let snapshot_key: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT snapshot_storage_key FROM module_artifact_data_snapshot_objects",
        ))
        .await
        .expect("snapshot key SQL")
        .expect("snapshot object")
        .try_get("", "snapshot_storage_key")
        .expect("snapshot key");
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_physical_keys
             WHERE storage_key=?1 AND tenant_id=?2 AND data_owner_id=?3
               AND namespace_instance_id=?4 AND state='published' AND retired_at IS NULL",
            vec![
                snapshot_key.clone().into(),
                tenant_id.to_string().into(),
                owner_id.to_string().into(),
                source.namespace_instance_id.to_string().into(),
            ],
        )
        .await,
        1
    );
    storage
        .objects
        .delete(&Path::from(snapshot_key.as_str()))
        .await
        .expect("simulate missing published snapshot bytes");
    assert!(matches!(
        service.create(create.clone()).await,
        Err(ArtifactDataError::SnapshotIntegrity)
    ));
    assert!(
        storage
            .objects
            .head(&Path::from(snapshot_key.as_str()))
            .await
            .is_err()
    );
    storage
        .objects
        .put(&Path::from(snapshot_key.as_str()), bytes.clone().into())
        .await
        .expect("restore immutable snapshot fixture bytes");
    execute(
        &db,
        "DELETE FROM module_artifact_data_objects WHERE namespace_instance_id=?1",
        vec![source.namespace_instance_id.to_string().into()],
    )
    .await;
    execute(
        &db,
        "UPDATE module_artifact_data_physical_keys SET retired_at=?1
         WHERE storage_key=?2 AND state='published' AND retired_at IS NULL",
        vec![now.into(), source_key.clone().into()],
    )
    .await;
    storage
        .objects
        .delete(&Path::from(source_key.as_str()))
        .await
        .expect("remove retired source bytes");
    // A committed snapshot replay reads its immutable snapshot target only;
    // it must not require or recreate its now-retired source object.
    assert_eq!(
        service
            .create(create.clone())
            .await
            .expect("replay committed snapshot"),
        snapshot
    );
    execute(
        &db,
        "UPDATE module_artifact_data_namespaces SET state='purged',purged_at=?1
         WHERE namespace_instance_id=?2",
        vec![now.into(), source.namespace_instance_id.to_string().into()],
    )
    .await;
    // Replay must precede mutable source eligibility even after purge.
    assert_eq!(
        service
            .create(create.clone())
            .await
            .expect("replay after source purge"),
        snapshot
    );
    let mut conflicting_create = create.clone();
    conflicting_create.expected_namespace_revision += 1;
    assert_eq!(
        service.create(conflicting_create).await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    let mut fresh_create = create.clone();
    fresh_create.context.idempotency_key = Uuid::new_v4();
    assert_eq!(
        service.create(fresh_create).await,
        Err(ArtifactDataError::SnapshotPrecondition)
    );
    storage
        .objects
        .put(
            &Path::from(snapshot_key.as_str()),
            bytes::Bytes::from_static(b"corrupt").into(),
        )
        .await
        .expect("corrupt bounded snapshot fixture");
    let restore = ArtifactDataRestoreRequest {
        snapshot_id: snapshot.snapshot_id,
        target: target.clone(),
        expected_namespace_revision: 1,
        context: ModuleCommandContext {
            idempotency_key: Uuid::new_v4(),
            ..context
        },
        reason: "Restore into empty staging".into(),
    };
    let target_values = || {
        vec![
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            target.namespace_instance_id.to_string().into(),
        ]
    };
    let mut dirty_row = target_values();
    dirty_row.push(now.into());
    execute(
        &db,
        "INSERT INTO module_artifact_data VALUES (?1,?2,?3,'existing','true',4,1,?4)",
        dirty_row,
    )
    .await;
    assert_eq!(
        service.restore(restore.clone()).await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    for sql in [
        "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds \
         WHERE holder_kind = 'restore'",
        "SELECT count(*) AS value FROM module_artifact_data_snapshot_copy_intents \
         WHERE operation_kind = 'restore'",
    ] {
        assert_eq!(scalar(&db, sql).await, 0);
    }
    execute(
        &db,
        "DELETE FROM module_artifact_data WHERE tenant_id=?1 AND data_owner_id=?2
         AND namespace_instance_id=?3 AND data_key='existing'",
        target_values(),
    )
    .await;
    assert!(matches!(
        service.restore(restore.clone()).await,
        Err(ArtifactDataError::SnapshotIntegrity)
    ));
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds WHERE released_at IS NULL"
        ).await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_operations"
        )
        .await,
        0
    );
    execute(
        &db,
        "UPDATE module_artifact_data_snapshots SET retain_until=?1",
        vec![(now - chrono::Duration::days(1)).into()],
    )
    .await;
    let collector = SeaOrmArtifactDataSnapshotCollectionService::new(
        db.clone(),
        storage.clone(),
        FixturePolicy {
            db: db.clone(),
            tenant_id,
            actor_id,
            owner_id,
        },
    );
    let collection = ArtifactDataSnapshotCollectionRequest {
        tenant_id,
        context: ModuleCommandContext {
            actor_id,
            tenant_id: Some(tenant_id),
            trace_id: "test:snapshot-collection".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        reason: "Collect expired fixture snapshot".into(),
        policy_snapshot_id: "fixture-approved-policy".into(),
        limit: 1,
    };
    let collection_policy = SnapshotArtifactDataSnapshotCollectionPolicy::new(
        collection.policy_snapshot_id.clone(),
        std::collections::HashMap::from([(
            snapshot.snapshot_id,
            ArtifactDataSnapshotCollectionRule {
                audit_hold: false,
                rollback_hold: false,
                collection_approved: true,
            },
        )]),
    )
    .expect("approved collection rule");
    assert_eq!(
        collector
            .collect(collection.clone(), &collection_policy)
            .await
            .expect("held collection")
            .collected,
        0
    );
    assert!(
        storage
            .objects
            .head(&Path::from(snapshot_key.as_str()))
            .await
            .is_ok()
    );
    let cancel = ArtifactDataRestoreCancelRequest {
        restore: restore.clone(),
        context: ModuleCommandContext {
            idempotency_key: Uuid::new_v4(),
            ..restore.context.clone()
        },
        reason: "Must not cancel after a reservation".into(),
    };
    assert!(matches!(
        service.cancel_restore_before_copy(cancel).await,
        Err(ArtifactDataError::RestorePrecondition)
    ));
    assert_eq!(scalar(&db, "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds WHERE released_at IS NULL").await, 1);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cancellations"
        )
        .await,
        0
    );
    let mut competing = restore.clone();
    competing.context.idempotency_key = Uuid::new_v4();
    assert!(matches!(
        service.restore(competing).await,
        Err(ArtifactDataError::RestorePrecondition)
    ));
    assert_eq!(scalar(&db, "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds WHERE released_at IS NULL").await, 1);
    let reserved: String = db.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT target_storage_key FROM module_artifact_data_snapshot_copy_intents WHERE operation_kind='restore'"))
        .await.expect("restore reservation SQL").expect("restore intent").try_get("","target_storage_key").expect("reserved key");
    storage
        .objects
        .put(&Path::from(snapshot_key.as_str()), bytes.clone().into())
        .await
        .expect("repair fixture bytes");
    // Model a worker lost after dispatch. A visible object is not evidence
    // that this attempt cannot still write; neither retry nor publish is safe.
    let effect_id = Uuid::new_v4();
    execute(
        &db,
        "INSERT INTO module_artifact_data_snapshot_put_effects
        (effect_id,tenant_id,intent_id,started_at)
        SELECT ?1,tenant_id,intent_id,?2 FROM module_artifact_data_snapshot_copy_intents
        WHERE operation_kind='restore'",
        vec![effect_id.to_string().into(), now.into()],
    )
    .await;
    assert!(service.restore(restore.clone()).await.is_err());
    storage
        .objects
        .put(&Path::from(reserved.as_str()), bytes.clone().into())
        .await
        .expect("simulate visible target despite unresolved dispatch");
    assert!(service.restore(restore.clone()).await.is_err());
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_operations"
        )
        .await,
        0
    );
    assert_eq!(scalar(&db, "SELECT count(*) AS value FROM module_artifact_data_snapshot_put_effects WHERE returned_at IS NULL").await, 1);
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "DELETE FROM module_artifact_data_snapshot_put_effects WHERE effect_id=?1",
            vec![effect_id.to_string().into()]
        ))
        .await
        .is_err()
    );
    let verifier = FixturePutVerifier {
        tenant_id,
        attestor_id: actor_id,
        effect_id,
        storage_key: reserved.clone(),
    };
    let reconciler = ArtifactDataSnapshotIntentService::new(db.clone(), storage.clone());
    // Reconcile while the intent really has no committed metadata parent.
    // The visible bytes alone cannot authorize either publication or deletion.
    let pending = reconciler
        .reconcile_stale_intents(tenant_id, Duration::ZERO)
        .await
        .expect("reconcile genuinely unresolved restore");
    assert_eq!(pending.total_scanned, 1);
    assert_eq!(pending.retained_unresolved, 1);
    assert_eq!(pending.committed_resumed, 0);
    assert!(
        storage
            .objects
            .head(&Path::from(reserved.as_str()))
            .await
            .is_ok()
    );

    let evidence = SnapshotPutReconciliation {
        tenant_id,
        effect_id,
        evidence_id: Uuid::new_v4(),
        evidence_digest: format!("sha256:{}", "a".repeat(64)),
        attestor_id: actor_id,
        disposition: SnapshotPutDisposition::TerminalNoFurtherEffects,
    };
    let mut denied = evidence.clone();
    denied.attestor_id = Uuid::new_v4();
    assert_eq!(
        reconciler.reconcile_put(denied, &verifier).await,
        Err(SnapshotIntentError::AuthorizationDenied)
    );
    let receipt = reconciler
        .reconcile_put(evidence.clone(), &verifier)
        .await
        .expect("verified fixture reconciliation");
    assert_eq!(
        reconciler.reconcile_put(evidence.clone(), &verifier).await,
        Ok(receipt)
    );
    let mut changed = evidence.clone();
    changed.evidence_digest = format!("sha256:{}", "b".repeat(64));
    assert_eq!(
        reconciler.reconcile_put(changed, &verifier).await,
        Err(SnapshotIntentError::IdempotencyConflict)
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_put_effects
        WHERE reconciled_at IS NOT NULL AND returned_at IS NULL AND outcome IS NULL"
        )
        .await,
        1
    );
    assert!(db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "UPDATE module_artifact_data_snapshot_put_effects SET returned_at=?1,outcome='success' WHERE effect_id=?2",
        vec![now.into(),effect_id.to_string().into()])).await.is_err());
    storage
        .objects
        .delete(&Path::from(reserved.as_str()))
        .await
        .expect("reset fixture target");
    let restored = service
        .restore(restore.clone())
        .await
        .expect("resume reserved restore");
    assert_eq!(restored.restored_records, 1);
    assert_eq!(restored.restored_objects, 1);
    assert_eq!(
        service
            .restore(restore.clone())
            .await
            .expect("exact terminal replay"),
        restored
    );
    let mut changed_reason = restore;
    changed_reason.reason = "Changed replay evidence".into();
    assert_eq!(
        service
            .restore(changed_reason)
            .await
            .expect("changed free-text reason replays restore"),
        restored
    );
    assert_eq!(
        storage
            .objects
            .get(&Path::from(reserved.as_str()))
            .await
            .expect("actual target")
            .bytes()
            .await
            .expect("target bytes"),
        bytes
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_copy_intents"
        )
        .await,
        2
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_copy_intents WHERE status='committed'"
        ).await,
        2
    );
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_physical_keys
             WHERE storage_key=?1 AND tenant_id=?2 AND data_owner_id=?3
               AND namespace_instance_id=?4 AND state='published' AND retired_at IS NULL",
            vec![
                reserved.clone().into(),
                tenant_id.to_string().into(),
                owner_id.to_string().into(),
                target.namespace_instance_id.to_string().into(),
            ],
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds WHERE released_at IS NULL"
        ).await,
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_namespaces WHERE state='purged' AND purged_at IS NOT NULL"
        ).await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_namespaces WHERE state='verified' AND verified_manifest_digest IS NOT NULL"
        ).await,
        1
    );
    assert_eq!(scalar(&db,"SELECT count(*) AS value FROM module_artifact_data_owner_references reference
        JOIN module_artifact_data_namespaces namespace USING (tenant_id,data_owner_id,namespace_instance_id)
        WHERE namespace.state='purged'").await,1);
    for sql in [
        "DELETE FROM module_artifact_data WHERE namespace_instance_id=?1",
        "UPDATE module_artifact_data SET revision=revision+1 WHERE namespace_instance_id=?1",
        "DELETE FROM module_artifact_data_objects WHERE namespace_instance_id=?1",
        "UPDATE module_artifact_data_namespaces SET state='staging' WHERE namespace_instance_id=?1",
        "UPDATE module_artifact_data_namespaces SET verified_manifest_digest=NULL WHERE namespace_instance_id=?1",
        "DELETE FROM module_artifact_data_namespaces WHERE namespace_instance_id=?1",
    ] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                vec![target.namespace_instance_id.to_string().into()]
            ))
            .await
            .is_err(),
            "sealed target: {sql}"
        );
    }
    assert_eq!(scalar(&db,"SELECT revision AS value FROM module_artifact_data record
        JOIN module_artifact_data_namespaces namespace USING (tenant_id,data_owner_id,namespace_instance_id)
        WHERE namespace.state='verified'").await,3);
    assert_eq!(scalar(&db,"SELECT revision AS value FROM module_artifact_data_objects object
        JOIN module_artifact_data_namespaces namespace USING (tenant_id,data_owner_id,namespace_instance_id)
        WHERE namespace.state='verified'").await,4);
    assert_eq!(scalar(&db,"SELECT count(*) AS value FROM module_artifact_data_indexes record
        JOIN module_artifact_data_namespaces namespace USING (tenant_id,data_owner_id,namespace_instance_id)
        WHERE namespace.state='verified' AND index_name='answer' AND index_value='42'").await,1);
    // A terminal receipt is not a fixture for an unfinished restore. Verify
    // that the database rejects reopening the exact completed copy.
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_copy_intents
             WHERE operation_kind='restore' AND status='committed'"
        )
        .await,
        1
    );
    assert!(
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_snapshot_copy_intents SET status='staging', committed_at=NULL
             WHERE operation_kind='restore' AND status='committed'",
        ))
        .await
        .is_err()
    );
    // Simulate a process crash after the durable collection decision and
    // physical-key retirement, but after the external delete has completed.
    // The resumed collector must accept NotFound only for this retired key.
    let collection_id = Uuid::new_v4();
    execute(
        &db,
        "INSERT INTO module_artifact_data_snapshot_collections
         (collection_id,tenant_id,snapshot_id,data_owner_id,namespace_instance_id,
          policy_snapshot_id,actor_id,trace_id,correlation_id,idempotency_key,reason,
          object_count,collecting_at,completed_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,?12,NULL)",
        vec![
            collection_id.to_string().into(),
            tenant_id.to_string().into(),
            snapshot.snapshot_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
            collection.policy_snapshot_id.clone().into(),
            actor_id.to_string().into(),
            collection.context.trace_id.clone().into(),
            collection.context.correlation_id.to_string().into(),
            collection.context.idempotency_key.to_string().into(),
            collection.reason.clone().into(),
            now.into(),
        ],
    )
    .await;
    execute(
        &db,
        "UPDATE module_artifact_data_snapshots SET status='collecting'
         WHERE tenant_id=?1 AND snapshot_id=?2 AND status='ready'",
        vec![
            tenant_id.to_string().into(),
            snapshot.snapshot_id.to_string().into(),
        ],
    )
    .await;
    execute(
        &db,
        "UPDATE module_artifact_data_physical_keys SET retired_at=?1
         WHERE storage_key=?2 AND tenant_id=?3 AND data_owner_id=?4
           AND namespace_instance_id=?5 AND state='published' AND retired_at IS NULL",
        vec![
            now.into(),
            snapshot_key.clone().into(),
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
        ],
    )
    .await;
    storage
        .objects
        .delete(&Path::from(snapshot_key.as_str()))
        .await
        .expect("simulate delete before collection completion");

    let resumed = collector
        .collect(collection, &collection_policy)
        .await
        .expect("resume retired snapshot collection");
    assert_eq!(resumed.collected, 1);
    assert_eq!(resumed.resumed, 1);
    // Collection retains the exact original create command, not the GC key.
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_collections
             WHERE snapshot_id=?1 AND create_idempotency_key=?2
               AND create_request_digest IS NOT NULL AND completed_at IS NOT NULL",
            vec![
                snapshot.snapshot_id.to_string().into(),
                create.context.idempotency_key.to_string().into()
            ],
        )
        .await,
        1
    );
    assert_eq!(
        service.create(create.clone()).await,
        Err(ArtifactDataError::SnapshotPrecondition)
    );
    let mut changed_create = create.clone();
    changed_create.expected_namespace_revision += 1;
    assert_eq!(
        service.create(changed_create).await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "DELETE FROM module_artifact_data_snapshot_collections WHERE snapshot_id=?1",
            vec![snapshot.snapshot_id.to_string().into()],
        ))
        .await
        .is_err()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(snapshot_key.as_str()))
            .await
            .is_err()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(reserved.as_str()))
            .await
            .is_ok()
    );
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_physical_keys
             WHERE storage_key=?1 AND state='published' AND retired_at IS NOT NULL",
            vec![snapshot_key.clone().into()],
        )
        .await,
        1
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_physical_keys SET retired_at=NULL WHERE storage_key=?1",
            vec![snapshot_key.clone().into()],
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_physical_keys SET state='reserved' WHERE storage_key=?1",
            vec![snapshot_key.clone().into()],
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "DELETE FROM module_artifact_data_physical_keys WHERE storage_key=?1",
            vec![snapshot_key.clone().into()],
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_snapshot_copy_intents
         SET source_namespace_instance_id=?1 WHERE operation_kind='snapshot'",
            vec![Uuid::new_v4().to_string().into()],
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_snapshot_copy_intents
         SET target_storage_key=?1 WHERE operation_kind='snapshot'",
            vec![Uuid::new_v4().to_string().into()],
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_snapshot_copy_intents
         SET source_storage_key=?1 WHERE operation_kind='snapshot'",
            vec![Uuid::new_v4().to_string().into()],
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_snapshot_copy_intents
         SET status='intent' WHERE operation_kind='snapshot' AND status='committed'",
            vec![],
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_snapshot_copy_intents
         SET committed_at=NULL WHERE operation_kind='snapshot' AND status='committed'",
            vec![],
        ))
        .await
        .is_err()
    );
    assert!(db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "DELETE FROM module_artifact_data_snapshot_copy_intents WHERE operation_kind='snapshot'",
        vec![],
    )).await.is_err());
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO module_artifact_data_physical_keys
         (storage_key,tenant_id,data_owner_id,namespace_instance_id,state)
         VALUES (?1,?2,?3,?4,'reserved')",
            vec![
                snapshot_key.into(),
                tenant_id.to_string().into(),
                owner_id.to_string().into(),
                source.namespace_instance_id.to_string().into(),
            ],
        ))
        .await
        .is_err()
    );
}

#[tokio::test]
async fn snapshot_collection_failure_does_not_block_an_independent_claim() {
    let db = Database::connect("sqlite::memory:").await.expect("sqlite");
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("outbox");
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&SchemaManager::new(&db))
            .await
            .expect("module migration");
    }
    let storage = StorageRuntime::in_memory();
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let owner_id = Uuid::new_v4();
    let now = Utc::now();
    let scope = ArtifactDataScope {
        tenant_id,
        data_owner_id: owner_id,
        namespace_instance_id: Uuid::new_v4(),
        data_contract_digest: format!(
            "sha256:{}",
            hex::encode(Sha256::digest(b"collection fixture"))
        ),
        module_slug: "snapshot_module".into(),
        data_contract_revision: 1,
        policy_revision: 1,
    };
    execute(&db, "INSERT INTO module_artifact_data_namespaces
        (tenant_id,data_owner_id,namespace_instance_id,module_slug,data_contract_revision,data_contract_digest,
         state,namespace_revision,purged_at,created_at,updated_at)
        VALUES (?1,?2,?3,?4,1,?5,'serving',1,NULL,?6,?6)",
        vec![tenant_id.to_string().into(), owner_id.to_string().into(),
             scope.namespace_instance_id.to_string().into(), scope.module_slug.clone().into(),
             scope.data_contract_digest.clone().into(), now.into()]).await;
    let policy = || FixturePolicy {
        db: db.clone(),
        tenant_id,
        actor_id,
        owner_id,
    };
    let context = || ModuleCommandContext {
        actor_id,
        tenant_id: Some(tenant_id),
        trace_id: "test:independent-collection".into(),
        correlation_id: Uuid::new_v4(),
        idempotency_key: Uuid::new_v4(),
    };
    let snapshots = SeaOrmArtifactDataSnapshotService::new(db.clone(), storage.clone(), policy());
    let mut ids = Vec::new();
    for _ in 0..2 {
        ids.push(
            snapshots
                .create(ArtifactDataSnapshotCreateRequest {
                    scope: scope.clone(),
                    expected_namespace_revision: 1,
                    context: context(),
                    reason: "Create collection fixture".into(),
                    retain_until: now,
                    legal_hold: false,
                })
                .await
                .expect("ready snapshot")
                .snapshot_id,
        );
    }
    // Simulate inconsistent interrupted work: no durable collection claim.
    // It must fail closed without starving an independent eligible snapshot.
    execute(
        &db,
        "UPDATE module_artifact_data_snapshots SET status='collecting' WHERE snapshot_id=?1",
        vec![ids[0].to_string().into()],
    )
    .await;
    let request = ArtifactDataSnapshotCollectionRequest {
        tenant_id,
        context: context(),
        reason: "Collect independent fixture".into(),
        policy_snapshot_id: "fixture-approved-policy".into(),
        limit: 1,
    };
    let collection_policy = SnapshotArtifactDataSnapshotCollectionPolicy::new(
        request.policy_snapshot_id.clone(),
        std::collections::HashMap::from([(
            ids[1],
            ArtifactDataSnapshotCollectionRule {
                audit_hold: false,
                rollback_hold: false,
                collection_approved: true,
            },
        )]),
    )
    .expect("approved collection policy");
    let collector = SeaOrmArtifactDataSnapshotCollectionService::new(db.clone(), storage, policy());
    assert!(matches!(
        collector.collect(request, &collection_policy).await,
        Err(ArtifactDataError::SnapshotCollectionPrecondition)
    ));
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshots
        WHERE snapshot_id=?1 AND status='collecting'",
            vec![ids[0].to_string().into()]
        )
        .await,
        1
    );
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshots
        WHERE snapshot_id=?1",
            vec![ids[1].to_string().into()]
        )
        .await,
        0
    );
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_collections
        WHERE snapshot_id=?1 AND completed_at IS NOT NULL",
            vec![ids[1].to_string().into()]
        )
        .await,
        1
    );
}

#[tokio::test]
async fn pre_copy_cancellation_is_terminal_and_releases_only_exact_hold() {
    let db = Database::connect("sqlite::memory:").await.expect("sqlite");
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("outbox");
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&SchemaManager::new(&db))
            .await
            .expect("module migration");
    }
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let owner_id = Uuid::new_v4();
    let now = Utc::now();
    let source = ArtifactDataScope {
        tenant_id,
        data_owner_id: owner_id,
        namespace_instance_id: Uuid::new_v4(),
        data_contract_digest: format!("sha256:{}", hex::encode(Sha256::digest(b"cancel fixture"))),
        module_slug: "snapshot_module".into(),
        data_contract_revision: 1,
        policy_revision: 1,
    };
    let target = ArtifactDataScope {
        namespace_instance_id: Uuid::new_v4(),
        ..source.clone()
    };
    for (scope, state) in [(&source, "serving"), (&target, "staging")] {
        execute(&db, "INSERT INTO module_artifact_data_namespaces
            (tenant_id,data_owner_id,namespace_instance_id,module_slug,data_contract_revision,data_contract_digest,
             state,namespace_revision,purged_at,created_at,updated_at)
            VALUES (?1,?2,?3,?4,1,?5,?6,1,NULL,?7,?7)",
            vec![tenant_id.to_string().into(), owner_id.to_string().into(),
                 scope.namespace_instance_id.to_string().into(), scope.module_slug.clone().into(),
                 scope.data_contract_digest.clone().into(), state.into(), now.into()]).await;
    }
    let context = || ModuleCommandContext {
        actor_id,
        tenant_id: Some(tenant_id),
        trace_id: "test:restore-cancel".into(),
        correlation_id: Uuid::new_v4(),
        idempotency_key: Uuid::new_v4(),
    };
    let storage = StorageRuntime::in_memory();
    let service = SeaOrmArtifactDataSnapshotService::new(
        db.clone(),
        storage.clone(),
        FixturePolicy {
            db: db.clone(),
            tenant_id,
            actor_id,
            owner_id,
        },
    );
    let snapshot = service
        .create(ArtifactDataSnapshotCreateRequest {
            scope: source,
            expected_namespace_revision: 1,
            context: context(),
            reason: "Capture empty fixture".into(),
            retain_until: now + chrono::Duration::days(1),
            legal_hold: false,
        })
        .await
        .expect("ready snapshot");
    let restore = ArtifactDataRestoreRequest {
        snapshot_id: snapshot.snapshot_id,
        target,
        expected_namespace_revision: 1,
        context: context(),
        reason: "Restore fixture".into(),
    };
    // Simulate a crash immediately after hold commit and before the first
    // intent reservation. Derive the same semantic identity as the owner.
    let mut identity = serde_json::to_value(&restore).expect("restore identity");
    let fields = identity.as_object_mut().expect("object");
    fields.remove("context");
    fields.remove("reason");
    fields.insert("actor_id".into(), serde_json::json!(actor_id));
    let digest = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(
            rustok_api::manifest_hash::canonical_json_bytes(&identity).expect("canonical identity")
        ))
    );
    let hold = |id: Uuid, kind: &str| {
        vec![
            tenant_id.to_string().into(),
            snapshot.snapshot_id.to_string().into(),
            kind.to_owned().into(),
            id.to_string().into(),
            owner_id.to_string().into(),
            restore.target.namespace_instance_id.to_string().into(),
            digest.clone().into(),
            now.into(),
        ]
    };
    let hold_sql = "INSERT INTO module_artifact_data_snapshot_holds
        (tenant_id,snapshot_id,holder_kind,holder_id,data_owner_id,namespace_instance_id,request_digest,created_at,released_at)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,NULL)";
    execute(
        &db,
        hold_sql,
        hold(restore.context.idempotency_key, "restore"),
    )
    .await;
    let independent = Uuid::new_v4();
    // An independent hold must not be touched by cancellation.
    execute(&db, hold_sql, hold(independent, "recovery")).await;
    let cancel = ArtifactDataRestoreCancelRequest {
        restore: restore.clone(),
        context: context(),
        reason: "Cancel before first copy".into(),
    };
    let receipt = service
        .cancel_restore_before_copy(cancel.clone())
        .await
        .expect("cancelled");
    assert_eq!(receipt.restore_id, restore.context.idempotency_key);
    let mut replay = cancel.clone();
    replay.reason = "Retry with different free text".into();
    assert_eq!(
        service
            .cancel_restore_before_copy(replay)
            .await
            .expect("replay"),
        receipt
    );
    let mut conflict = cancel;
    conflict.context.idempotency_key = Uuid::new_v4();
    assert_eq!(
        service.cancel_restore_before_copy(conflict).await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    assert_eq!(
        service.restore(restore.clone()).await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cancellations"
        )
        .await,
        1
    );
    assert_eq!(scalar(&db, "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds WHERE holder_kind='restore' AND released_at IS NULL").await, 0);
    assert_eq!(scalar(&db, "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds WHERE holder_kind='recovery' AND released_at IS NULL").await, 1);
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            hold_sql,
            hold(restore.context.idempotency_key, "restore"),
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "DELETE FROM module_artifact_data_restore_cancellations",
        ))
        .await
        .is_err()
    );
    let insert = db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        "INSERT INTO module_artifact_data_snapshot_copy_intents
         (intent_id,tenant_id,data_owner_id,namespace_instance_id,source_namespace_instance_id,
          snapshot_id,operation_id,operation_request_digest,request_digest,operation_kind,object_name,
          source_storage_key,target_storage_key,digest_sha256,size_bytes,status,created_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8,'restore','object','private/source','private/target',?8,1,'intent',?9)",
        vec![Uuid::new_v4().to_string().into(), tenant_id.to_string().into(), owner_id.to_string().into(),
             restore.target.namespace_instance_id.to_string().into(),
             snapshot.scope.namespace_instance_id.to_string().into(), snapshot.snapshot_id.to_string().into(),
             restore.context.idempotency_key.to_string().into(), digest.clone().into(), now.into()],
    )).await;
    assert!(
        insert
            .expect_err("late copy intent must fail")
            .to_string()
            .contains("active exact hold")
    );

    // An empty inventory is still an explicit immutable cleanup decision.
    // It cannot be confused with a completed cancellation or hold release.
    let mut empty = restore.clone();
    empty.context = context();
    empty.target.namespace_instance_id = Uuid::new_v4();
    execute(&db, "INSERT INTO module_artifact_data_namespaces
        (tenant_id,data_owner_id,namespace_instance_id,module_slug,data_contract_revision,data_contract_digest,
         state,namespace_revision,purged_at,created_at,updated_at)
        VALUES (?1,?2,?3,?4,1,?5,'staging',1,NULL,?6,?6)",
        vec![tenant_id.to_string().into(),owner_id.to_string().into(),
             empty.target.namespace_instance_id.to_string().into(),empty.target.module_slug.clone().into(),
             empty.target.data_contract_digest.clone().into(),now.into()]).await;
    let mut empty_hold = hold(empty.context.idempotency_key, "restore");
    empty_hold[5] = empty.target.namespace_instance_id.to_string().into();
    let mut empty_identity = serde_json::to_value(&empty).expect("empty restore identity");
    let fields = empty_identity.as_object_mut().expect("object");
    fields.remove("context");
    fields.remove("reason");
    fields.insert("actor_id".into(), serde_json::json!(actor_id));
    empty_hold[6] = format!(
        "sha256:{}",
        hex::encode(Sha256::digest(
            rustok_api::manifest_hash::canonical_json_bytes(&empty_identity)
                .expect("canonical empty identity")
        ))
    )
    .into();
    execute(&db, hold_sql, empty_hold).await;
    let empty_cancel = ArtifactDataRestoreCancelRequest {
        restore: empty.clone(),
        context: context(),
        reason: "Close empty restore".into(),
    };
    service
        .begin_restore_cancellation(empty_cancel.clone())
        .await
        .expect("empty drain");
    let empty_preflight = service
        .preflight_restore_cleanup(empty_cancel.clone())
        .await
        .expect("empty inventory");
    assert_eq!(empty_preflight.reserved_objects, 0);
    let evidence = ArtifactDataRestoreCleanupEvidence {
        inventory_digest: empty_preflight.inventory_digest.clone(),
        evidence_id: Uuid::new_v4(),
        evidence_digest: digest.clone(),
    };
    let denied = FixtureCleanupVerifier {
        allowed: false,
        storage: storage.clone(),
    };
    let allowed = FixtureCleanupVerifier {
        allowed: true,
        storage: storage.clone(),
    };
    assert_eq!(
        service
            .authorize_restore_cleanup(empty_cancel.clone(), evidence.clone(), &denied)
            .await,
        Err(ArtifactDataError::PolicyDenied)
    );
    let mut stale = evidence.clone();
    stale.inventory_digest = digest.clone();
    assert_eq!(
        service
            .authorize_restore_cleanup(empty_cancel.clone(), stale, &allowed)
            .await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cleanup_authorizations"
        )
        .await,
        0
    );
    let authorization = service
        .authorize_restore_cleanup(empty_cancel.clone(), evidence.clone(), &allowed)
        .await
        .expect("durable authorization");
    assert_eq!(authorization.preflight, empty_preflight);
    assert_eq!(
        service
            .authorize_restore_cleanup(empty_cancel.clone(), evidence.clone(), &allowed)
            .await,
        Ok(authorization.clone())
    );
    let absence = service
        .execute_restore_cleanup(empty_cancel.clone(), evidence.clone(), &allowed)
        .await
        .expect("explicit empty absence");
    assert_eq!(absence.authorization, authorization);
    assert_eq!(
        service
            .execute_restore_cleanup(empty_cancel.clone(), evidence.clone(), &allowed)
            .await,
        Ok(absence)
    );
    assert_eq!(
        service
            .authorize_restore_cleanup(empty_cancel.clone(), evidence.clone(), &denied)
            .await,
        Err(ArtifactDataError::PolicyDenied)
    );
    let mut conflicting = evidence;
    conflicting.evidence_id = Uuid::new_v4();
    assert_eq!(
        service
            .authorize_restore_cleanup(empty_cancel, conflicting, &allowed)
            .await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cleanup_authorizations"
        )
        .await,
        1
    );
    assert!(
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "DELETE FROM module_artifact_data_restore_cleanup_authorizations"
        ))
        .await
        .is_err()
    );
    assert!(
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "UPDATE module_artifact_data_restore_cleanup_authorizations SET reserved_objects=1"
        ))
        .await
        .is_err()
    );
    assert!(db.execute_raw(Statement::from_string(DbBackend::Sqlite,
        "INSERT OR REPLACE INTO module_artifact_data_restore_cleanup_authorizations SELECT * FROM module_artifact_data_restore_cleanup_authorizations")).await.is_err());
    assert_eq!(
        service.restore(empty).await,
        Err(ArtifactDataError::RestorePrecondition)
    );

    // A distinct restore can enter the durable drain while retaining its hold.
    let mut draining = restore.clone();
    draining.context = context();
    execute(
        &db,
        hold_sql,
        hold(draining.context.idempotency_key, "restore"),
    )
    .await;
    // Model an already admitted restore attempt. These are synthetic ledger
    // rows, not a claim that an actual provider request has been sent.
    let intent_id = Uuid::new_v4();
    let effect_id = Uuid::new_v4();
    let key = ObjectKey::chronological(
        "module-artifact-data",
        ObjectZone::Objects,
        ObjectScope::Namespace {
            tenant_id,
            owner_id,
            instance_id: draining.target.namespace_instance_id,
        },
        now,
        Uuid::new_v4(),
        "restore",
    )
    .expect("reserved fixture key")
    .to_string();
    execute(&db, "INSERT INTO module_artifact_data_snapshot_copy_intents
        (intent_id,tenant_id,data_owner_id,namespace_instance_id,source_namespace_instance_id,
         snapshot_id,operation_id,operation_request_digest,request_digest,operation_kind,object_name,
         source_storage_key,target_storage_key,digest_sha256,size_bytes,status,created_at)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8,'restore','object','private/source',?9,?8,1,'intent',?10)",
        vec![intent_id.to_string().into(),tenant_id.to_string().into(),owner_id.to_string().into(),
             draining.target.namespace_instance_id.to_string().into(),snapshot.scope.namespace_instance_id.to_string().into(),
             snapshot.snapshot_id.to_string().into(),draining.context.idempotency_key.to_string().into(),
             digest.clone().into(),key.clone().into(),now.into()]).await;
    execute(
        &db,
        "INSERT INTO module_artifact_data_physical_keys
        (storage_key,tenant_id,data_owner_id,namespace_instance_id,state)
        VALUES (?1,?2,?3,?4,'reserved')",
        vec![
            key.clone().into(),
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            draining.target.namespace_instance_id.to_string().into(),
        ],
    )
    .await;
    let effect_sql = "INSERT INTO module_artifact_data_snapshot_put_effects
        (effect_id,tenant_id,intent_id,started_at) VALUES (?1,?2,?3,?4)";
    let effect_values = |id: Uuid| {
        vec![
            id.to_string().into(),
            tenant_id.to_string().into(),
            intent_id.to_string().into(),
            now.into(),
        ]
    };
    execute(&db, effect_sql, effect_values(effect_id)).await;
    let request = ArtifactDataRestoreCancelRequest {
        restore: draining.clone(),
        context: context(),
        reason: "Close restore copy admission".into(),
    };
    let receipt = service
        .begin_restore_cancellation(request.clone())
        .await
        .expect("start drain");
    assert_eq!(
        service.preflight_restore_cleanup(request.clone()).await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    let abandon_sql =
        "UPDATE module_artifact_data_physical_keys SET abandoned_at=?1 WHERE storage_key=?2";
    let abandon_values = || vec![now.into(), key.clone().into()];
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            abandon_sql,
            abandon_values()
        ))
        .await
        .is_err()
    );
    assert_eq!(
        service.begin_restore_cancellation(request.clone()).await,
        Ok(receipt)
    );
    let mut wrong = request.clone();
    wrong.context.idempotency_key = Uuid::new_v4();
    assert_eq!(
        service.begin_restore_cancellation(wrong).await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    assert_eq!(
        service.restore(draining.clone()).await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    // Existing terminal settlement is allowed; only new admissions close.
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_put_effects
        WHERE returned_at IS NULL AND reconciled_at IS NULL"
        )
        .await,
        1
    );
    execute(
        &db,
        "UPDATE module_artifact_data_snapshot_put_effects SET returned_at=?1,outcome='success'
        WHERE effect_id=?2",
        vec![now.into(), effect_id.to_string().into()],
    )
    .await;
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            effect_sql,
            effect_values(Uuid::new_v4())
        ))
        .await
        .expect_err("closed hold must reject new PUT")
        .to_string()
        .contains("Restore PUT admission is closed")
    );
    // This synthetic intent has no matching source manifest entry. Even
    // after settlement it is not an authorized cleanup target.
    assert_eq!(
        service.preflight_restore_cleanup(request.clone()).await,
        Err(ArtifactDataError::SnapshotIntegrity)
    );
    // Exercise the SQL-side terminal transition only. The synthetic
    // manifest remains invalid and cannot obtain cleanup authorization.
    execute(&db, abandon_sql, abandon_values()).await;
    assert_eq!(scalar_with(&db, "SELECT count(*) AS value FROM module_artifact_data_physical_keys
        WHERE storage_key=?1 AND state='reserved' AND abandoned_at IS NOT NULL AND retired_at IS NULL",
        vec![key.clone().into()]).await, 1);
    for sql in [
        "UPDATE module_artifact_data_physical_keys SET state='published' WHERE storage_key=?1",
        "UPDATE module_artifact_data_physical_keys SET abandoned_at=NULL WHERE storage_key=?1",
        "DELETE FROM module_artifact_data_physical_keys WHERE storage_key=?1",
    ] {
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                vec![key.clone().into()]
            ))
            .await
            .is_err()
        );
    }
    assert!(service.cancel_restore_before_copy(request).await.is_err());
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds
        WHERE holder_kind='restore' AND released_at IS NULL AND drain_cancel_id IS NOT NULL"
        )
        .await,
        2
    );
    assert!(db.execute_raw(Statement::from_string(DbBackend::Sqlite,
        "UPDATE module_artifact_data_snapshot_holds SET drain_cancel_id=NULL WHERE drain_cancel_id IS NOT NULL"
    )).await.is_err());
    assert!(
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "DELETE FROM module_artifact_data_snapshot_holds WHERE drain_cancel_id IS NOT NULL"
        ))
        .await
        .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn drained_restore_cleanup_authorization_abandons_exact_keys_atomically() {
    let db = Database::connect("sqlite::memory:").await.expect("sqlite");
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("outbox");
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in ModulesModule.migrations() {
        migration
            .up(&SchemaManager::new(&db))
            .await
            .expect("module migration");
    }
    let root = FixtureRoot::new();
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: root.0.display().to_string(),
        fsync: true,
        ..Default::default()
    })
    .expect("real local storage");
    let tenant_id = Uuid::new_v4();
    let owner_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let source = ArtifactDataScope {
        tenant_id,
        data_owner_id: owner_id,
        namespace_instance_id: Uuid::new_v4(),
        data_contract_digest: format!(
            "sha256:{}",
            hex::encode(Sha256::digest(b"fixture data contract"))
        ),
        module_slug: "snapshot_module".into(),
        data_contract_revision: 1,
        policy_revision: 1,
    };
    let target = ArtifactDataScope {
        namespace_instance_id: Uuid::new_v4(),
        ..source.clone()
    };
    let now = Utc::now();
    for (scope, state) in [(&source, "serving"), (&target, "staging")] {
        execute(&db,"INSERT INTO module_artifact_data_namespaces
            (tenant_id,data_owner_id,namespace_instance_id,module_slug,data_contract_revision,data_contract_digest,
             state,namespace_revision,purged_at,created_at,updated_at) VALUES (?1,?2,?3,?4,1,?5,?6,1,NULL,?7,?7)",
            vec![tenant_id.to_string().into(),owner_id.to_string().into(),scope.namespace_instance_id.to_string().into(),
                 scope.module_slug.clone().into(),scope.data_contract_digest.clone().into(),state.into(),now.into()]).await;
    }
    execute(
        &db,
        "INSERT INTO module_artifact_data_owner_references VALUES (?1,?2,?3,1)",
        vec![
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
        ],
    )
    .await;
    let bytes = bytes::Bytes::from_static(b"actual snapshot payload");
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
    let source_key = ObjectKey::chronological(
        "module-artifact-data",
        ObjectZone::Objects,
        ObjectScope::Namespace {
            tenant_id,
            owner_id,
            instance_id: source.namespace_instance_id,
        },
        now,
        Uuid::new_v4(),
        "bin",
    )
    .expect("source private key")
    .to_string();
    storage
        .objects
        .put(&Path::from(source_key.as_str()), bytes.clone().into())
        .await
        .expect("publish source bytes");
    execute(&db,"INSERT INTO module_artifact_data_objects
        (tenant_id,data_owner_id,namespace_instance_id,object_name,storage_key,content_type,size_bytes,digest_sha256,
         revision,created_at,updated_at) VALUES (?1,?2,?3,'payload',?4,'application/octet-stream',?5,?6,4,?7,?7)",
        vec![tenant_id.to_string().into(),owner_id.to_string().into(),source.namespace_instance_id.to_string().into(),
             source_key.clone().into(),i64::try_from(bytes.len()).expect("size").into(),digest.into(),now.into()]).await;
    execute(
        &db,
        "INSERT INTO module_artifact_data_physical_keys
         (storage_key,tenant_id,data_owner_id,namespace_instance_id,state)
         VALUES (?1,?2,?3,?4,'reserved')",
        vec![
            source_key.clone().into(),
            tenant_id.to_string().into(),
            owner_id.to_string().into(),
            source.namespace_instance_id.to_string().into(),
        ],
    )
    .await;
    execute(
        &db,
        "UPDATE module_artifact_data_physical_keys SET state='published' WHERE storage_key=?1",
        vec![source_key.clone().into()],
    )
    .await;
    let context = ModuleCommandContext {
        actor_id,
        tenant_id: Some(tenant_id),
        trace_id: "test:snapshot-intents".into(),
        correlation_id: Uuid::new_v4(),
        idempotency_key: Uuid::new_v4(),
    };
    let service = SeaOrmArtifactDataSnapshotService::new(
        db.clone(),
        storage.clone(),
        FixturePolicy {
            db: db.clone(),
            tenant_id,
            actor_id,
            owner_id,
        },
    );
    let create = ArtifactDataSnapshotCreateRequest {
        scope: source.clone(),
        expected_namespace_revision: 1,
        context: context.clone(),
        reason: "Capture fixture".into(),
        retain_until: now + chrono::Duration::days(1),
        legal_hold: false,
    };
    let snapshot = service
        .create(create.clone())
        .await
        .expect("copy and finalize actual snapshot");
    assert_eq!(
        service
            .create(create.clone())
            .await
            .expect("exact snapshot replay"),
        snapshot
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_copy_intents"
        )
        .await,
        1
    );
    let snapshot_key: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT snapshot_storage_key FROM module_artifact_data_snapshot_objects",
        ))
        .await
        .expect("snapshot key SQL")
        .expect("snapshot object")
        .try_get("", "snapshot_storage_key")
        .expect("snapshot key");
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_physical_keys
             WHERE storage_key=?1 AND tenant_id=?2 AND data_owner_id=?3
               AND namespace_instance_id=?4 AND state='published' AND retired_at IS NULL",
            vec![
                snapshot_key.clone().into(),
                tenant_id.to_string().into(),
                owner_id.to_string().into(),
                source.namespace_instance_id.to_string().into(),
            ],
        )
        .await,
        1
    );

    // Failure after reservation but before dispatch leaves a real,
    // manifest-bound reserved restore key with no unresolved PUT.
    storage
        .objects
        .put(
            &Path::from(snapshot_key.as_str()),
            bytes::Bytes::from_static(b"corrupt").into(),
        )
        .await
        .expect("corrupt source fixture");
    let restore = ArtifactDataRestoreRequest {
        snapshot_id: snapshot.snapshot_id,
        target: target.clone(),
        expected_namespace_revision: 1,
        context: ModuleCommandContext {
            idempotency_key: Uuid::new_v4(),
            ..context.clone()
        },
        reason: "Reserve failed restore".into(),
    };
    assert_eq!(
        service.restore(restore.clone()).await,
        Err(ArtifactDataError::SnapshotIntegrity)
    );
    let key: String = db.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT target_storage_key FROM module_artifact_data_snapshot_copy_intents WHERE operation_kind='restore'"))
        .await.expect("intent query").expect("restore intent").try_get("","target_storage_key").expect("key");
    storage
        .objects
        .put(&Path::from(snapshot_key.as_str()), bytes.clone().into())
        .await
        .expect("repair source");
    storage
        .objects
        .put(&Path::from(key.as_str()), bytes.clone().into())
        .await
        .expect("fixture orphan bytes");
    let request = ArtifactDataRestoreCancelRequest {
        restore: restore.clone(),
        context: ModuleCommandContext {
            idempotency_key: Uuid::new_v4(),
            ..context
        },
        reason: "Close failed restore".into(),
    };
    service
        .begin_restore_cancellation(request.clone())
        .await
        .expect("drain");
    let preflight = service
        .preflight_restore_cleanup(request.clone())
        .await
        .expect("exact inventory");
    assert_eq!(preflight.reserved_objects, 1);
    let evidence = ArtifactDataRestoreCleanupEvidence {
        inventory_digest: preflight.inventory_digest.clone(),
        evidence_id: Uuid::new_v4(),
        evidence_digest: format!("sha256:{}", "a".repeat(64)),
    };
    let allowed = FixtureCleanupVerifier {
        allowed: true,
        storage: storage.clone(),
    };
    let denied = FixtureCleanupVerifier {
        allowed: false,
        storage: storage.clone(),
    };
    assert_eq!(
        service
            .authorize_restore_cleanup(request.clone(), evidence.clone(), &denied)
            .await,
        Err(ArtifactDataError::PolicyDenied)
    );
    assert_eq!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );
    // Force a failure after abandonment, before the receipt can commit.
    db.execute_unprepared("CREATE TRIGGER fixture_cleanup_receipt_failure BEFORE INSERT ON
        module_artifact_data_restore_cleanup_authorizations BEGIN SELECT RAISE(ABORT,'fixture failure'); END")
        .await.expect("install failure injection");
    assert!(
        service
            .authorize_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await
            .is_err()
    );
    assert_eq!(
        scalar_with(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_physical_keys
        WHERE storage_key=?1 AND state='reserved' AND abandoned_at IS NULL",
            vec![key.clone().into()]
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cleanup_authorizations"
        )
        .await,
        0
    );
    db.execute_unprepared("DROP TRIGGER fixture_cleanup_receipt_failure")
        .await
        .expect("remove failure injection");
    let receipt = service
        .authorize_restore_cleanup(request.clone(), evidence.clone(), &allowed)
        .await
        .expect("atomic decision");
    assert_eq!(receipt.preflight, preflight);
    assert_eq!(
        service
            .authorize_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await,
        Ok(receipt.clone())
    );
    assert_eq!(scalar_with(&db, "SELECT count(*) AS value FROM module_artifact_data_physical_keys
        WHERE storage_key=?1 AND state='reserved' AND abandoned_at IS NOT NULL AND retired_at IS NULL",
        vec![key.clone().into()]).await, 1);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cleanup_authorizations"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds
        WHERE holder_kind='restore' AND released_at IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cancellations"
        )
        .await,
        0
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(snapshot_key.as_str()))
            .await
            .is_ok()
    );
    assert_eq!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &denied)
            .await,
        Err(ArtifactDataError::PolicyDenied)
    );
    let mut wrong = evidence.clone();
    wrong.evidence_id = Uuid::new_v4();
    assert_eq!(
        service
            .execute_restore_cleanup(request.clone(), wrong, &allowed)
            .await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );

    let completion = format!("sha256:{}", "b".repeat(64));
    assert_eq!(
        service
            .finalize_restore_cleanup(
                request.clone(),
                evidence.clone(),
                completion.clone(),
                &allowed
            )
            .await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    // A different runtime, even with the same logical keys, must not get
    // deletion or absence authority from the original evidence.
    let wrong_storage = StorageRuntime::in_memory();
    wrong_storage
        .objects
        .put(&Path::from(key.as_str()), bytes.clone().into())
        .await
        .expect("other deployment");
    let wrong_service = SeaOrmArtifactDataSnapshotService::new(
        db.clone(),
        wrong_storage.clone(),
        FixturePolicy {
            db: db.clone(),
            tenant_id,
            actor_id,
            owner_id,
        },
    );
    assert_eq!(
        wrong_service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await,
        Err(ArtifactDataError::PolicyDenied)
    );
    assert!(
        wrong_storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );

    // No provider effect is admitted if the durable reservation fails.
    db.execute_unprepared("CREATE TRIGGER fixture_delete_admission_failure BEFORE INSERT ON
        module_artifact_data_restore_delete_effects BEGIN SELECT RAISE(ABORT,'fixture failure'); END")
        .await.expect("install admission failure");
    assert!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await
            .is_err()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_delete_effects"
        )
        .await,
        0
    );
    db.execute_unprepared("DROP TRIGGER fixture_delete_admission_failure")
        .await
        .expect("remove admission failure");

    // Provider succeeds but the durable return cannot commit.
    db.execute_unprepared(
        "CREATE TRIGGER fixture_delete_return_failure BEFORE UPDATE ON
        module_artifact_data_restore_delete_effects WHEN NEW.returned_at IS NOT NULL
        BEGIN SELECT RAISE(ABORT,'fixture failure'); END",
    )
    .await
    .expect("inject return failure");
    assert!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await
            .is_err()
    );
    assert!(matches!(
        storage.objects.head(&Path::from(key.as_str())).await,
        Err(object_store::Error::NotFound { .. })
    ));
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_delete_effects
        WHERE returned_at IS NULL AND reconciled_at IS NULL"
        )
        .await,
        1
    );
    db.execute_unprepared("DROP TRIGGER fixture_delete_return_failure")
        .await
        .expect("remove return failure");
    assert!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await
            .is_err()
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cleanup_absences"
        )
        .await,
        0
    );
    let attestation = ArtifactDataRestoreDeleteReconciliation {
        storage_key: key.clone(),
        evidence_id: Uuid::new_v4(),
        evidence_digest: format!("sha256:{}", "d".repeat(64)),
        attestor_id: Uuid::new_v4(),
    };
    assert_eq!(
        service
            .reconcile_restore_delete(
                request.clone(),
                evidence.clone(),
                attestation.clone(),
                &denied
            )
            .await,
        Err(ArtifactDataError::PolicyDenied)
    );
    let mut reused = attestation.clone();
    reused.evidence_id = evidence.evidence_id;
    assert_eq!(
        service
            .reconcile_restore_delete(request.clone(), evidence.clone(), reused, &allowed)
            .await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    let reconciled = service
        .reconcile_restore_delete(
            request.clone(),
            evidence.clone(),
            attestation.clone(),
            &allowed,
        )
        .await
        .expect("independently settled");
    assert_eq!(
        service
            .reconcile_restore_delete(
                request.clone(),
                evidence.clone(),
                attestation.clone(),
                &allowed
            )
            .await,
        Ok(reconciled)
    );
    let mut conflicting = attestation;
    conflicting.attestor_id = Uuid::new_v4();
    assert_eq!(
        service
            .reconcile_restore_delete(request.clone(), evidence.clone(), conflicting, &allowed)
            .await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    assert!(
        db.execute_unprepared(
            "UPDATE module_artifact_data_restore_delete_effects SET returned_at=started_at"
        )
        .await
        .is_err()
    );

    // Simulate a crash before durable aggregate observation.
    db.execute_unprepared("CREATE TRIGGER fixture_cleanup_absence_failure BEFORE INSERT ON
        module_artifact_data_restore_cleanup_absences BEGIN SELECT RAISE(ABORT,'fixture failure'); END")
        .await.expect("install observation failure");
    assert!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await
            .is_err()
    );
    assert!(matches!(
        storage.objects.head(&Path::from(key.as_str())).await,
        Err(object_store::Error::NotFound { .. })
    ));
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cleanup_absences"
        )
        .await,
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds
        WHERE holder_kind='restore' AND released_at IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_delete_effects
        WHERE returned_at IS NULL AND reconciled_at IS NOT NULL"
        )
        .await,
        1
    );
    // A reconciled delete is not permission to delete reappeared bytes,
    // even if the aggregate absence receipt failed to commit.
    storage
        .objects
        .put(&Path::from(key.as_str()), bytes.clone().into())
        .await
        .expect("simulate reappearance");
    assert!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await
            .is_err()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );
    storage
        .objects
        .delete(&Path::from(key.as_str()))
        .await
        .expect("fixture external repair");
    for sql in [
        "UPDATE module_artifact_data_restore_delete_effects SET reconciled_at=NULL",
        "UPDATE module_artifact_data_restore_delete_effects SET reconciliation_attestor_id=NULL",
        "DELETE FROM module_artifact_data_restore_delete_effects",
        "INSERT OR REPLACE INTO module_artifact_data_restore_delete_effects SELECT * FROM module_artifact_data_restore_delete_effects",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err());
    }
    db.execute_unprepared("DROP TRIGGER fixture_cleanup_absence_failure")
        .await
        .expect("remove failure injection");
    let absence = service
        .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
        .await
        .expect("resume already absent key");
    assert_eq!(absence.authorization, receipt);
    assert_eq!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await,
        Ok(absence)
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cleanup_absences"
        )
        .await,
        1
    );
    for sql in [
        "UPDATE module_artifact_data_restore_cleanup_absences SET object_count=0",
        "DELETE FROM module_artifact_data_restore_cleanup_absences",
        "INSERT OR REPLACE INTO module_artifact_data_restore_cleanup_absences SELECT * FROM module_artifact_data_restore_cleanup_absences",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err());
    }

    // Exercise the SQL-side version journal guards with a synthetic provider
    // identity; the actual runtime here is Local, not AWS.
    let attempt_id = Uuid::new_v4();
    let executor = Uuid::new_v4();
    let insert = format!("INSERT INTO module_artifact_data_restore_version_attempts
        (attempt_id,tenant_id,data_owner_id,namespace_instance_id,restore_id,executor_id,
         bucket_owner,bucket,region,storage_key,version_id,delete_marker,plan_digest,fence_digest,deployment_digest,started_at)
        SELECT '{}',tenant_id,data_owner_id,namespace_instance_id,restore_id,'{}',
         '123456789012','fixture-bucket','eu-west-1','{}','version-fixture',FALSE,
         'sha256:{}','sha256:{}','sha256:{}',authorized_at
        FROM module_artifact_data_restore_cleanup_authorizations",
        attempt_id,executor,key,"1".repeat(64),"2".repeat(64),"3".repeat(64));
    db.execute_unprepared(&insert)
        .await
        .expect("fixture version admission");
    assert!(
        db.execute_unprepared(
            &insert
                .replace(&attempt_id.to_string(), &Uuid::new_v4().to_string())
                .replace("version-fixture", "second-version")
        )
        .await
        .is_err()
    );
    assert!(
        db.execute_unprepared(&insert.replace("INSERT INTO", "INSERT OR REPLACE INTO"))
            .await
            .is_err()
    );
    assert!(
        service
            .finalize_restore_cleanup(
                request.clone(),
                evidence.clone(),
                completion.clone(),
                &allowed
            )
            .await
            .is_err()
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds
        WHERE holder_kind='restore' AND released_at IS NULL"
        )
        .await,
        1
    );
    let settle = format!(
        "UPDATE module_artifact_data_restore_version_attempts SET
        settled_at=started_at,settlement_evidence_id='{}',settlement_evidence_digest='sha256:{}',
        settlement_attestor_id='{}'",
        Uuid::new_v4(),
        "4".repeat(64),
        Uuid::new_v4()
    );
    db.execute_unprepared(&settle)
        .await
        .expect("fixture independent settlement");
    assert!(
        db.execute_unprepared(
            &insert
                .replace(&attempt_id.to_string(), &Uuid::new_v4().to_string())
                .replace("eu-west-1", "us-east-1")
        )
        .await
        .is_err()
    );
    assert!(
        db.execute_unprepared("DELETE FROM module_artifact_data_restore_version_attempts")
            .await
            .is_err()
    );
    assert!(
        db.execute_unprepared(
            "UPDATE module_artifact_data_restore_version_attempts SET settled_at=NULL"
        )
        .await
        .is_err()
    );

    // Recovery or a broken writer fence can reintroduce bytes. A previous
    // observation must never be presented as a fresh successful cleanup.
    storage
        .objects
        .put(&Path::from(key.as_str()), bytes.clone().into())
        .await
        .expect("simulate reappearance");
    assert!(
        service
            .execute_restore_cleanup(request.clone(), evidence.clone(), &allowed)
            .await
            .is_err()
    );
    assert!(
        service
            .finalize_restore_cleanup(
                request.clone(),
                evidence.clone(),
                completion.clone(),
                &allowed
            )
            .await
            .is_err()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(key.as_str()))
            .await
            .is_ok()
    );
    assert!(
        storage
            .objects
            .head(&Path::from(snapshot_key.as_str()))
            .await
            .is_ok()
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds
        WHERE holder_kind='restore' AND released_at IS NULL"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cancellations"
        )
        .await,
        0
    );
    assert_eq!(
        service.restore(restore.clone()).await,
        Err(ArtifactDataError::RestorePrecondition)
    );

    // Restore the fixture's external fence and remove the reintroduced
    // bytes out of band. Finalization is a separate operation, never DELETE.
    storage
        .objects
        .delete(&Path::from(key.as_str()))
        .await
        .expect("fixture external repair");
    assert_eq!(
        service
            .finalize_restore_cleanup(
                request.clone(),
                evidence.clone(),
                completion.clone(),
                &denied
            )
            .await,
        Err(ArtifactDataError::PolicyDenied)
    );
    db.execute_unprepared(
        "CREATE TRIGGER fixture_release_failure BEFORE UPDATE ON
        module_artifact_data_snapshot_holds WHEN NEW.released_at IS NOT NULL
        BEGIN SELECT RAISE(ABORT,'fixture release failure'); END",
    )
    .await
    .expect("inject release failure");
    assert!(
        service
            .finalize_restore_cleanup(
                request.clone(),
                evidence.clone(),
                completion.clone(),
                &allowed
            )
            .await
            .is_err()
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cancellations"
        )
        .await,
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds
        WHERE holder_kind='restore' AND released_at IS NULL"
        )
        .await,
        1
    );
    db.execute_unprepared("DROP TRIGGER fixture_release_failure")
        .await
        .expect("remove release failure");
    let terminal = service
        .finalize_restore_cleanup(
            request.clone(),
            evidence.clone(),
            completion.clone(),
            &allowed,
        )
        .await
        .expect("atomic terminal cancellation");
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_restore_cancellations
        WHERE cleanup_completion_digest IS NOT NULL"
        )
        .await,
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) AS value FROM module_artifact_data_snapshot_holds
        WHERE holder_kind='restore' AND released_at IS NOT NULL AND drain_cancel_id IS NULL"
        )
        .await,
        1
    );
    assert!(
        db.execute_unprepared(
            "UPDATE module_artifact_data_snapshot_holds SET released_at=NULL
        WHERE holder_kind='restore'"
        )
        .await
        .is_err()
    );
    assert!(
        db.execute_unprepared(
            "INSERT OR REPLACE INTO module_artifact_data_restore_cancellations
        SELECT * FROM module_artifact_data_restore_cancellations"
        )
        .await
        .is_err()
    );
    assert_eq!(
        service
            .finalize_restore_cleanup(
                request.clone(),
                evidence.clone(),
                completion.clone(),
                &allowed
            )
            .await,
        Ok(terminal.clone())
    );
    assert_eq!(
        service
            .finalize_restore_cleanup(
                request.clone(),
                evidence.clone(),
                format!("sha256:{}", "c".repeat(64)),
                &allowed
            )
            .await,
        Err(ArtifactDataError::IdempotencyConflict)
    );
    assert_eq!(
        service.restore(restore).await,
        Err(ArtifactDataError::RestorePrecondition)
    );
    // Replay must not consult the source snapshot, even after collection.
    db.execute_unprepared("DELETE FROM module_artifact_data_snapshots")
        .await
        .expect("fixture remove source metadata");
    assert_eq!(
        service
            .finalize_restore_cleanup(request, evidence, completion, &allowed)
            .await,
        Ok(terminal)
    );
}
